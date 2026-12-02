"""Tests leave nothing in %TEMP% (#1540, #1567: thousands of their folders had piled up there).

Rust tests make their folders with tests/support/scratch.rs (`crate::scratch::temp_dir()`), in the
build target. Python tests use tempfile.TemporaryDirectory, or register the removal on the line(s)
right after making the folder; lab scripts use labkit.temp_folder or temp_config. PowerShell and
JavaScript remove what they make there in a `finally`. This reads the source only and catches the
common ways around that, not every one.

    python -m unittest scripts/test_temp_folders.py
"""
import re
import subprocess
import unittest
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

MARK = 'The real %TEMP%:'  # why a test names the real folder, in a comment on the line or the 3 above

# Uses outside tests, each as (the function it is in, the line). A use anywhere else in the same
# file, or in a Rust test module, does not stand in for one of these.
RUST_PRODUCT = {
    'app/src/foxglove/firmware_update.rs': [  # the flash lock
        ('lock', '.unwrap_or_else(|| std::env::temp_dir().join("foxglove-flash.lock"));')],
    'app/src/foxglove/overlay_profile.rs': [  # an .ini it removes itself
        ('temp_ini', 'std::env::temp_dir().join(format!(')],
    'app/src/foxglove/plugin_install.rs': [  # cfg(not(test)): unpacking a plugin
        ('zip_dir', 'let base = std::env::temp_dir();')],
    'crates/foxglove-lab/src/changes.rs': [  # where the lab's guard keeps its notes
        ('temp_folder', '.unwrap_or_else(std::env::temp_dir)')],
    'crates/foxglove-lab/src/injections.rs': [  # fallback without LOCALAPPDATA
        ('path', '.unwrap_or_else(std::env::temp_dir)')],
    'crates/hideout/src/discover.rs': [  # cfg(not(test)): staging an install
        ('staging', 'let base = std::env::temp_dir();')],
}
PYTHON_PRODUCT = {
    'scripts/flash/foxglove_flash.py': [  # the flash lock, and where a typing check reports
        ('', "LOCK = Path(os.environ.get('TEMP') or os.environ.get('TMPDIR') or '.') / 'foxglove-flash.lock'"),
        ('typing_check', "out = Path(os.environ.get('TEMP', root)) / f'foxglove-flash-typing-{half}'")],
    'scripts/lab/labkit.py': [
        ('away', "Path(os.environ.get('LOCALAPPDATA', tempfile.gettempdir())) / 'Foxglove' / 'lab-injections.log')"),
        ('temp_folder', 'folder = Path(tempfile.mkdtemp(prefix=prefix))'),  # removed at exit
        ('lights_note', "return Path(tempfile.gettempdir()) / f'foxglove-lab-lights-{pid or os.getpid()}.txt'")],
    'scripts/lab/restore_guard.py': [
        ('lights_note', "return os.path.join(tempfile.gettempdir(), f'foxglove-lab-lights-{lab_pid}.txt')")],
    'scripts/lab/slot_read.py': [  # backups, which are kept
        ('main', "folder = Path(tempfile.gettempdir()) / 'foxglove-slot-backups' / time.strftime('%Y%m%d-%H%M%S')")],
    'scripts/lab/test_resilience.py': [  # a test that only compares a path with it
        ('test_the_row_1_run_recorded_fresh_boot_pass_and_typing_blocked',
         'self.assertTrue(TMP_REPO.is_relative_to(tempfile.gettempdir()))')],
}
SHELL_PRODUCT = {
    'scripts/lab/quiet-launch.ps1': [  # fallback without LOCALAPPDATA
        ('', "$LabDir = Join-Path $(if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { [IO.Path]::GetTempPath() }) 'Foxglove\\lab'")],
    'scripts/ops/demo-up.ps1': [  # the demo's home, which stays
        ('Get-DemoHome', "$h = if ($Requested) { $Requested } else { Join-Path ([IO.Path]::GetTempPath()) 'hideout-demo' }")],
    'scripts/ops/gc-targets.ps1': [  # a list-only robocopy's target: nothing made
        ('Get-DirBytes', '$o = & robocopy $Path "$env:TEMP\\gc-none" /L /S /NJH /NFL /NDL /NC /NP /XJ /R:0 /W:0 /BYTES 2>$null')],
    'scripts/pack-identity.ps1': [  # packing the identity package
        ('', '$copy = Join-Path ([IO.Path]::GetTempPath()) "foxglove-identity-$PID"')],
}

ENV = r"""['"](?:TEMP|TMP|TMPDIR)['"]"""
RUST = re.compile(
    r'\benv::temp_dir\b'
    r'|\buse\s[^;]*?\benv\b[^;]*?\btemp_dir\b'  # also nested: use std::{env::{self, temp_dir}}
    r'|\buse\s[^;]*?\benv(?:::\*|\s+as\s+\w)'
    r'|\bvar(?:_os)?\(\s*' + ENV + r'|\benv!\(\s*' + ENV +
    r'|\bGetTempPath2?[AW]?\b|\bGetTempFileName')
RUST_TESTS = re.compile(r'^([ \t]*)#\[cfg\((?:all\()?\s*test\b[^\n]*\n(?:[ \t]*#\[[^\n]*\n)*'
                        r'[ \t]*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{[ \t]*\n', re.M)

MAKERS = r'(?:mkdtemp|mkstemp|mktemp|NamedTemporaryFile|TemporaryDirectory)'
PYTHON_MAKE = re.compile(r'(?<!def )\b' + MAKERS + r'\s*\(')
PYTHON_NAMED = re.compile(
    r'\bgettempdirb?\b|\btempfile\.tempdir\b'
    r'|\b(?:environ(?:\.get\(|\[)|getenv\()\s*' + ENV + r'(?!\s*\]\s*=[^=])'
    r"""|\bexpandvars\([^)\n]*(?:%|\$\{?)(?:TEMP|TMP)\b"""
    r'|\bfrom\s+tempfile\s+import\b[^\n]*\b' + MAKERS + r'\s+as\b'
    r'|\btempfile\.(?:mkdtemp|mkstemp|mktemp)\b(?!\s*\()')

POWERSHELL = re.compile(
    r'(?i)\bGetTempPath\b|\bGetTempFileName\b|\bNew-TemporaryFile\b'
    r'|\$\{?env:(?:TEMP|TMP)\b(?!\}?\s*=[^=])|(?<![{$])\bEnv:\\?(?:TEMP|TMP)\b'
    r'|\bGetEnvironmentVariable\(\s*' + ENV)
JAVASCRIPT = re.compile(
    r'\btmpdir\s*(?:\(|as\b)|\bmkdtemp(?:Sync)?\s*(?:\(|as\b)'
    r"""|\bprocess\.env(?:\.|\[\s*['"])(?:TEMP|TMP|TMPDIR)\b""")


def blank_comments(text, start):
    """`text` with its whole-line comments blanked, so a mention in prose is not a use."""
    return '\n'.join('' if line.lstrip().startswith(start) else line for line in text.split('\n'))


def line_of(code, at):
    return code.count('\n', 0, at)


def marked(lines, at):
    return any(MARK in line for line in lines[max(0, at - 3):at + 1])


def closing(code, at, pair):
    """Where the bracket opened at `at` closes (the end of `code` if it never does)."""
    depth = 0
    for i in range(at, len(code)):
        depth += (code[i] == pair[0]) - (code[i] == pair[1])
        if depth == 0:
            return i
    return len(code)


def rust_sites(text):
    """Line numbers that name the real %TEMP% with no reason given."""
    lines = text.split('\n')
    code = blank_comments(text, '//')
    found = {line_of(code, m.start()) for m in RUST.finditer(code)}
    return [at + 1 for at in sorted(found) if not marked(lines, at)]


def in_rust_tests(text, number):
    """Whether line `number` is inside a `#[cfg(test)] mod`, which rustfmt closes at its indent."""
    text = text.replace('\r\n', '\n')
    for m in RUST_TESTS.finditer(text):
        first = line_of(text, m.end())
        end = re.compile('^' + m.group(1) + r'\}', re.M).search(text, m.end())
        last = line_of(text, end.start()) if end else len(text)
        if first < number <= last + 1:
            return True
    return False


def python_sites(text):
    """Line numbers that make a temp file or folder with no removal next to it, or that name the
    real temp folder with no reason given."""
    lines = text.split('\n')
    code = blank_comments(text, '#')
    found = set()
    for m in PYTHON_NAMED.finditer(code):
        at = line_of(code, m.start())
        if not marked(lines, at):
            found.add(at)
    for m in PYTHON_MAKE.finditer(code):
        end = closing(code, m.end() - 1, '()')
        args, at, last = code[m.end():end], line_of(code, m.start()), line_of(code, end)
        # These two remove what they make, unless told not to.
        if re.match(r'NamedTemporaryFile|TemporaryDirectory', m.group()):
            if not re.search(r'\bdelete\s*=\s*False\b', args):
                continue
        inside = re.search(r'\bdir\s*=(?!\s*None\b)', args)  # in a folder the caller names and removes
        cleaned = any(re.search(r'\badd(?:Class|Module)?Cleanup\(', near) for near in lines[at:last + 4])
        if not inside and not cleaned:
            found.add(at)
    return [at + 1 for at in sorted(found)]


def removed_in_finally(code, names, removal):
    blocks = [code[m.end() - 1:closing(code, m.end() - 1, '{}')]
              for m in re.finditer(r'(?i)\bfinally\s*\{', code)]
    return bool(names) and all(
        any(re.search(removal.format(re.escape(name)), block) for block in blocks) for name in names)


def script_sites(text, uses, comment, assigned, removal):
    lines = text.split('\n')
    code = blank_comments(text, comment)
    found = set()
    for m in uses.finditer(code):
        at = line_of(code, m.start())
        line = code.split('\n')[at]
        if line.lstrip().startswith('import ') and not re.search(r'\bas\b', line):
            continue
        if not marked(lines, at) and not removed_in_finally(code, re.findall(assigned, line), removal):
            found.add(at)
    return [at + 1 for at in sorted(found)]


def powershell_sites(text):
    """Line numbers that use the real %TEMP%, unless what the line assigns is removed in a finally."""
    return script_sites(text, POWERSHELL, '#', r'\$(\w+)\s*=',
                        r'(?i)\bRemove-Item\b[^\n|;]*\${}(?![\w\\])')


def javascript_sites(text):
    """The same for JavaScript."""
    return script_sites(text, JAVASCRIPT, '//', r'\b(?:const|let|var)\s+(\w+)\s*=',
                        r'\brm(?:Sync)?\(\s*{}\b(?!\s*[+.])')


def key(text, number):
    """(the function or class line `number` is in, that line), as the allowed uses are written."""
    lines = text.split('\n')
    line = lines[number - 1]
    indent = len(line) - len(line.lstrip())
    for before in reversed(lines[:number - 1]):
        m = re.match(r'(\s*)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?(?:fn|def|class|function)\s+([\w-]+)',
                     before)
        if m and len(m.group(1)) < indent:
            return m.group(2), line.strip()
    return '', line.strip()


def judge(files, scan, allowed, tests=None):
    """What is wrong in `files` ((name, text) pairs): {name: lines}, and the allowed uses not found."""
    wrong, gone, seen = {}, {}, set()
    for name, text in files:
        seen.add(name)
        left = Counter(allowed.get(name, ()))
        for number in scan(text):
            use = key(text, number)
            if left[use] > 0 and not (tests and tests(text, number)):
                left[use] -= 1
            else:
                wrong.setdefault(name, []).append(number)
        if +left:
            gone[name] = sorted(left.elements())
    gone.update({name: sorted(uses) for name, uses in allowed.items() if name not in seen})
    return wrong, gone


def sources(*patterns):
    out = subprocess.run(['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard', '--', *patterns],
                         cwd=ROOT, check=True, capture_output=True, timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout
    for name in filter(None, out.decode('utf-8').split('\0')):
        path = ROOT / name
        if path.is_file() and path != Path(__file__).resolve():
            yield name, path.read_text(encoding='utf-8', errors='replace')


class TempFolders(unittest.TestCase):
    def check(self, patterns, scan, allowed, advice, tests=None):
        wrong, gone = judge(sources(*patterns), scan, allowed, tests)
        self.assertEqual(wrong, {}, f'{advice} (file: lines)')
        self.assertEqual(gone, {}, 'listed here but no longer in the file (as written, outside tests)')

    def test_rust(self):
        self.check(['*.rs'], rust_sites, RUST_PRODUCT,
                   f'a test uses crate::scratch::temp_dir(); one that only looks at the real folder says why: // {MARK}',
                   in_rust_tests)

    def test_python(self):
        self.check(['*.py'], python_sites, PYTHON_PRODUCT,
                   'use TemporaryDirectory, addCleanup right after, or labkit.temp_folder; '
                   f'a test that only reads the real folder says why: # {MARK}')

    def test_powershell(self):
        self.check(['*.ps1', '*.psm1'], powershell_sites, SHELL_PRODUCT,
                   'assign it to a variable and Remove-Item that in a finally')

    def test_javascript(self):
        self.check(['*.js', '*.mjs', '*.cjs', '*.ts'], javascript_sites, {},
                   'assign it to a const and rmSync that in a finally')


class Scans(unittest.TestCase):
    def test_rust_uses_are_found(self):
        for use in ('let d = std::env::temp_dir();', 'let d = env::temp_dir().join("x");',
                    '.unwrap_or_else(std::env::temp_dir)', 'use std::env::{\n    args, temp_dir,\n};',
                    'use std::{env::{self, temp_dir}, fs};', 'use std::{\n    env::{temp_dir as t},\n};',
                    'use std::env as e;', 'use std::env::*;',
                    'let d = std::env::var("TEMP").unwrap();', 'env::var_os("TMP")', 'env!("TEMP")',
                    'unsafe { GetTempPath2W(Some(&mut buf)) };'):
            self.assertTrue(rust_sites(use), use)

    def test_rust_scratch_comments_and_marked_sites_pass(self):
        for fine in ('let d = crate::scratch::temp_dir();', '/// in place of `std::env::temp_dir()`',
                     f'// {MARK} only read.\nlet d = std::env::temp_dir();', 'use std::env;\nfn temp_dir() {}',
                     'std::env::var("TEMPLATE")'):
            self.assertEqual(rust_sites(fine), [], fine)

    def test_python_uses_are_found(self):
        for use in ('d = tempfile.mkdtemp()', 'p = mktemp(suffix=".x")',
                    'f = tempfile.NamedTemporaryFile("w", delete=False)',
                    'f = tempfile.NamedTemporaryFile(\n    "w",\n    delete=False)',
                    'd = tempfile.TemporaryDirectory(delete=False)', 'd = mkdtemp(dir=None)',
                    'd = Path(tempfile.gettempdir()) / "x"\nd.mkdir()', 'd = mkdtemp(dir=tempfile.gettempdir())',
                    'from tempfile import gettempdir', 'from tempfile import mkdtemp as make',
                    'make = tempfile.mkdtemp', 'os.mkdir(os.environ["TEMP"] + "/x")',
                    'p = os.getenv("TMP")', 'os.environ.get("TEMP", ".")',
                    'os.path.expandvars(r"%TEMP%\\x")'):
            self.assertEqual(python_sites(use)[:1], [1], use)

    def test_python_removed_ones_pass(self):
        for fine in ('d = mkdtemp()\nself.addCleanup(shutil.rmtree, d)', 'd = mkdtemp(dir=TMP.name)',
                     'd = mkdtemp(\n    prefix="x",\n)\nself.addCleanup(shutil.rmtree, d)',
                     'with tempfile.TemporaryDirectory() as d:\n    pass', 'f = tempfile.NamedTemporaryFile("w")',
                     'os.environ["TEMP"] = str(own)', f'# {MARK} only read.\nos.chdir(tempfile.gettempdir())'):
            self.assertEqual(python_sites(fine), [], fine)

    def test_powershell(self):
        for use in ('$d = Join-Path ([IO.Path]::GetTempPath()) "x"', 'mkdir "$env:TEMP\\x"',
                    '$f = New-TemporaryFile', 'Set-Content ${env:TMP}\\x y',
                    '$d = "$env:TEMP\\x"\ntry { } finally { Remove-Item $d\\sub }',
                    '$d = "$env:TEMP\\x"\nRemove-Item $d',
                    '$a = [IO.Path]::GetTempFileName(); $b = [IO.Path]::GetTempFileName()\n'
                    'try { } finally { Remove-Item $a }'):
            self.assertEqual(powershell_sites(use), [1], use)
        for fine in ('$d = "$env:TEMP\\x"\ntry { } finally {\n  foreach ($s in $x) { }\n  Remove-Item -Recurse $d }',
                     '# $env:TEMP in prose', '$env:TEMP = $own'):
            self.assertEqual(powershell_sites(fine), [], fine)

    def test_javascript(self):
        for use in ('const d = mkdtempSync(join(tmpdir(), "x-"));', 'writeFileSync(join(os.tmpdir(), "x"), y);',
                    'const t = process.env.TEMP;', 'import { tmpdir as t } from "node:os";'):
            self.assertEqual(javascript_sites(use), [1], use)
        for fine in ('import { mkdtempSync } from "node:fs";\nimport { tmpdir } from "node:os";',
                     'const d = mkdtempSync(join(tmpdir(), "x-"));\ntry { } finally { rmSync(d, o); }'):
            self.assertEqual(javascript_sites(fine), [], fine)

    def test_a_test_use_does_not_replace_a_product_use(self):
        allowed = {'a.rs': [('stage', 'let d = std::env::temp_dir();')]}
        product = 'fn stage() {\n    let d = std::env::temp_dir();\n}\n'
        tests = '#[cfg(test)]\nmod tests {\n    fn stage() {\n        let d = std::env::temp_dir();\n    }\n}\n'

        def run(text):
            return judge([('a.rs', text)], rust_sites, allowed, in_rust_tests)

        self.assertEqual(run(product), ({}, {}))
        for moved in (tests, product.replace('stage', 'a_test'), product.replace('let d', 'let e')):
            wrong, gone = run(moved)
            self.assertTrue(wrong and gone, moved)
        self.assertTrue(run(product + tests)[0], 'a second one')
        self.assertTrue(judge([], rust_sites, allowed)[1], 'the file is gone')


if __name__ == '__main__':
    unittest.main()
