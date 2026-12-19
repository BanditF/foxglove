"""No tracked (or new) text file names a real person's user folder (#1839: the repo is public).

A path under Users with a drive letter, /c/ or C$ in front must use one of the made-up names in
PLACEHOLDERS, or a form such as %USERPROFILE%, <you> or $env:USERNAME. Scripts that need a real
folder work it out (Path.home(), $env:USERPROFILE, scripts/local_config.py).

    python scripts/check_personal_paths.py              # the repo
    python scripts/check_personal_paths.py --self-test
"""
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Made-up names used in tests and examples, and Windows' own folders. Lower case.
PLACEHOLDERS = frozenset("""
a al bandit comfyui default emilk fox me name par placeholder public some someone
someone-with-a-long-name someon~1 t u user username x you …
""".split())

# Not checked: other people's code, and agent role files (the owner's configuration).
SKIP = ('.claude/', 'vendor/', 'app/vendor/')

SEP = r'(?:\\+|/+)'
USER_PATH = re.compile(
    r'(?:\b[A-Za-z]:|(?<![\w.])/(?:mnt/)?[a-z]|\b[A-Za-z]\$)' + SEP + 'users' + SEP +
    r'''([^\\/\s"'`<>|*?%$:;,(){}\[\]]+)''', re.I)


def findings(text):
    """[(line number, the name)] for every user folder that is not a made-up one."""
    out = []
    for number, line in enumerate(text.splitlines(), 1):
        for m in USER_PATH.finditer(line):
            name = m.group(1).rstrip('.').lower()
            if name and name not in PLACEHOLDERS:
                out.append((number, m.group(1)))
    return out


def files():
    out = subprocess.run(['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard'],
                         cwd=ROOT, check=True, capture_output=True, timeout=60,
                         creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout
    for name in filter(None, out.decode('utf-8').split('\0')):
        path = ROOT / name
        if not name.startswith(SKIP) and path.is_file():
            data = path.read_bytes()
            if b'\0' not in data:
                yield name, data.decode('utf-8', errors='replace')


def self_test():
    name = 'js' + 'mith'  # built here so this file passes its own check
    bs = '\\'
    for template in ('C:{0}Users{0}{1}{0}x', 'c:{0}{0}users{0}{0}{1}', 'C:/Users/{1}/x', '/c/Users/{1}/x',
                     '{0}{0}localhost{0}C${0}Users{0}{1}', '/mnt/c/Users/{1}', '"C:{0}Users{0}{1}"'):
        line = template.format(bs, name)
        assert findings(line) == [(1, name)], line
    for line in (r'C:\Users\you\x', r'C:\Users\<name>\x', r'C:\Users\%USERNAME%', r'C:\Users\$env:USERNAME',
                 r'C:\Users\{name}', 'https://host.invalid/users/' + name, r'C:\Users\Public.', 'Users/' + name):
        assert findings(line) == [], line


def main(argv):
    if argv[1:] == ['--self-test']:
        self_test()
        print('check_personal_paths: self-test passed')
        return 0
    wrong = [f'{f}:{n}' for f, text in files() for n, _ in findings(text)]
    for where in wrong:
        print(f'{where}: a user folder that is not a made-up name')
    if wrong:
        print('Use C:\\Users\\you, %USERPROFILE% or <you>; in a script, work the folder out.')
        return 1
    print('check_personal_paths: ok')
    return 0


if __name__ == '__main__':
    sys.stdout.reconfigure(encoding='utf-8')
    sys.exit(main(sys.argv))
