"""Tests never touch a real host (#1855, after a mutation check fetched the real ComfyUI archive).

Every test and mutation script is read, not run. It fails here when a test script
  - names a real host in a URL (anything but loopback, the reserved .invalid/.test/.example names and
    the XML namespace hosts), or
  - makes, or could make, a network call: a download, an HTTP client, curl, BITS, a git fetch/push,
    a package manager, gh, winget, cargo install/fetch.
Rust is checked in tests/ folders, tests.rs files and the #[cfg(test)] mod of every source file (the app's real
HTTP client, ureq, lives in app/src): HTTP client crates, connects that are not loopback, Command::new of a
network tool, real-host URLs.
What it does NOT catch: a URL or host built at run time ("https://" + host), a network call spelled in a way not
in the lists above, a test helper that is not named like a test and is not in a tests folder, and anything in
a language not listed. It is a net for the common forms, not proof; the walls inside the scripts and the guard
in scripts/ops/test-guard.ps1 are what keep a test off the network.
A test that names tools/comfyui-install.ps1 must also set FOXGLOVE_TEST_MODE.
A justified use is listed in scripts/test_real_hosts_allowlist.txt (path, rule, a pattern for that line, why;
tab separated): a hit is allowed only when its own line matches. A pattern that matches nothing fails too. Scripts that really run a downloader do it
under the guard in scripts/ops/test-guard.ps1 (FOXGLOVE_TEST_MODE=1, a fake host, a fake downloader).

    python -m unittest scripts/test_no_real_hosts.py
"""
import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ALLOWLIST = Path(__file__).with_name('test_real_hosts_allowlist.txt')

SCHEME = r'(?:https?|ftps?|wss?|sftp|ssh|git\+ssh|git)'
URL = re.compile(SCHEME + r'''://([^/?#\s'"`)<>\\]+)''', re.I)
SCP = re.compile(r'\bgit@([A-Za-z0-9][A-Za-z0-9.-]*):')
FAKE_HOST = re.compile(r'(^|\.)(invalid|test|example|localhost)$|^(localhost|127\.\d+\.\d+\.\d+|::1|0\.0\.0\.0'
                       r'|(www\.)?example\.(com|org|net)|www\.w3\.org|schemas\.microsoft\.com'
                       r'|schemas\.openxmlformats\.org|purl\.org)$')
NETWORK = re.compile(
    r'Invoke-WebRequest|Invoke-RestMethod|\biwr\b|\birm\b|\bcurl\b|\bwget\b|WebClient|HttpWebRequest|HttpClient|'
    r'Start-BitsTransfer|\bbitsadmin\b|certutil\b.*-urlcache|urllib\.request|urllib3|urlopen|'
    r'\brequests\.(get|post|put|head|session)|http\.client|\bhttpx\b|\baiohttp\b|\bftplib\b|\bsmtplib\b|'
    r'\bgit\s+(-C\s+\S+\s+)?(fetch|clone|pull|push|ls-remote|submodule\s+update|remote\s+update)\b|'
    r'\bpip3?\s+(install|download)\b|\bnpm\s+(install|ci)\b|\bnpx\b|\byarn\b|\bpnpm\b|\bchoco\b|\bscoop\b|\bwinget\b|'
    r'\buv\s+(sync|run|pip|add|lock|tool)\b|'
    r'\bcargo\s+(build|test|check|clippy|doc|metadata|install|fetch|update|publish|run|nextest)\b|'
    r'\bgh\s+(api|pr|issue|release|repo|run|auth|workflow|search|gist|label|project)\b|'
    r'fetch\(|XMLHttpRequest|nslookup|Resolve-DnsName|Test-NetConnection|Test-Connection|'
    r'Net\.Sockets\.(TcpClient|UdpClient)|getaddrinfo|gethostbyname|\bping(\.exe)?\b')
CONNECT = re.compile(r'create_connection|socket\.connect|\.connect_ex\(')
CONNECT_NAME = re.compile(r'\.connect(?:_ex)?\(\(\s*[\'"]([^\'"]+)[\'"]')
LOCAL = re.compile(r'127\.0\.0\.1|localhost|::1', re.I)
RUST_CLIENT = re.compile(r'\b(reqwest|ureq|isahc|attohttpc|surf|hyper_util|hyper|curl|minreq)::|use (reqwest|ureq|isahc|attohttpc|minreq|hyper)\b')
RUST_CONNECT = re.compile(r'TcpStream::connect|\.send_to\(|to_socket_addrs')
RUST_LOCAL = re.compile(r'LOCALHOST|127\.0\.0\.1|localhost|Ipv4Addr::new\(127')
RUST_COMMAND = re.compile(r'Command::new\(\s*"(curl|wget|git|gh|cargo|pip3?|npm|npx|uv|winget|ping|certutil|bitsadmin)')
CFG_TEST = re.compile(r'^\s*#\[cfg\((test|all\(test)')
MOD = re.compile(r'^\s*(pub(\([a-z]+\))?\s+)?mod\s+\w+\s*\{?')
# A script a test runs that can connect: it may be named only by a test that also sets test mode (scripts/ops/test-guard.ps1).
GUARDED_TOOLS = ('comfyui-install.ps1',)


def is_test_file(name):
    p = Path(name)
    parts = p.parts
    if 'vendor' in parts or p.suffix not in ('.py', '.ps1', '.psm1', '.sh', '.js', '.mjs', '.cjs', '.ts', '.rs', '.cmd', '.bat', '.vbs'):
        return False
    base = p.name
    return (base.startswith(('test_', 'test-')) or 'mutat' in base.lower() or base == 'tests.rs'
            or 'tests' in parts[:-1])


def is_rust_with_inline_tests(name):
    return name.endswith('.rs') and not is_test_file(name) and 'vendor' not in Path(name).parts


def host_of(authority):
    """The real host of a URL's authority: userinfo and port dropped, brackets removed."""
    host = authority.rsplit('@', 1)[-1]
    if host.startswith('['):
        return host[1:].split(']')[0].lower()
    return host.split(':')[0].lower()


def scan(name, text):
    """[(line number, rule, line)] for one test file (for a Rust source file, its #[cfg(test)] part only)."""
    found = []
    rust = name.endswith('.rs')
    lines = text.splitlines()
    first = 1
    if rust and is_rust_with_inline_tests(name):
        at = next((i for i, l in enumerate(lines) if CFG_TEST.match(l)
                   and any(MOD.match(x) for x in lines[i:i + 4])), None)
        if at is None:
            return found
        first = at + 1
    for number, line in enumerate(lines, 1):
        if number < first:
            continue
        add = lambda rule: found.append((number, rule, line))
        if rust:
            if RUST_CLIENT.search(line):
                add('client')
            if RUST_CONNECT.search(line) and not RUST_LOCAL.search(line):
                add('connect')
            if RUST_COMMAND.search(line):
                add('network')
        else:
            if NETWORK.search(line):
                add('network')
            if CONNECT.search(line) and not LOCAL.search(line):
                add('connect')
            m = CONNECT_NAME.search(line)
            if m and not LOCAL.search(m.group(1)):
                add('connect')
        for m in URL.finditer(line):
            if not FAKE_HOST.search(host_of(m.group(1))):
                add('url')
        for m in SCP.finditer(line):
            if not FAKE_HOST.search(m.group(1).lower()):
                add('url')
    return found


def mentions_unguarded_tool(name, text):
    """A test that names a download-capable tool must also set test mode."""
    if not is_test_file(name) or name.endswith('.rs'):
        return []
    out = []
    for tool in GUARDED_TOOLS:
        if tool in text and 'FOXGLOVE_TEST_MODE' not in text:
            out.append(f'{name} {tool}')
    return out


def read_allowlist(text):
    """[(path, rule, compiled pattern, why)]: the pattern is searched in the offending line itself."""
    allowed = []
    for raw in text.splitlines():
        if not raw.strip() or raw.startswith('#'):
            continue
        parts = [x.strip() for x in raw.split('\t')]
        if len(parts) != 4 or not all(parts):
            raise ValueError(f'allow-list line needs path, rule, line pattern and why separated by tabs: {raw!r}')
        allowed.append((parts[0], parts[1], re.compile(parts[2]), parts[3]))
    return allowed


def judge(files, allowed):
    """(wrong, stale, unguarded): findings no entry covers, entries that matched no line, and tool mentions without test mode."""
    wrong, hit, unguarded = [], set(), []
    for name, text in files:
        unguarded += mentions_unguarded_tool(name, text)
        for number, rule, line in scan(name, text):
            for i, (path, r, pattern, _) in enumerate(allowed):
                if path == name and r == rule and pattern.search(line):
                    hit.add(i)
                    break
            else:
                wrong.append(f'{name}:{number} {rule}: {line.strip()[:100]}')
    stale = sorted(f'{a[0]} {a[1]} {a[2].pattern}' for i, a in enumerate(allowed) if i not in hit)
    return wrong, stale, unguarded


def sources():
    out = subprocess.run(['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard'],
                         cwd=ROOT, check=True, capture_output=True, timeout=60,
                         creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout
    for name in filter(None, out.decode('utf-8').split('\0')):
        path = ROOT / name
        if (is_test_file(name) or is_rust_with_inline_tests(name)) and path.is_file() and path != Path(__file__).resolve():
            yield name, path.read_text(encoding='utf-8', errors='replace')


ADVICE = ('a test never reaches a real host: use a fake (fake.test, loopback, .invalid), a stub exe or a fake downloader '
          'under scripts/ops/test-guard.ps1; a use that is only text or goes to a stub is listed with its reason in '
          'scripts/test_real_hosts_allowlist.txt (path, rule, a pattern for that line, why)')


class NoRealHosts(unittest.TestCase):
    def test_repo(self):
        allowed = read_allowlist(ALLOWLIST.read_text(encoding='utf-8'))
        wrong, stale, unguarded = judge(sources(), allowed)
        self.assertEqual(wrong, [], ADVICE)
        self.assertEqual(stale, [], 'listed in test_real_hosts_allowlist.txt but no line matches any more')
        self.assertEqual(unguarded, [], 'a test that runs a download-capable tool must set FOXGLOVE_TEST_MODE (scripts/ops/test-guard.ps1)')


class Rules(unittest.TestCase):
    def rules(self, name, text):
        return sorted({rule for _, rule, _ in scan(name, text)})

    def test_a_real_host_url_is_found(self):
        self.assertEqual(self.rules('scripts/test_x.py', 'u = "https://codeload.github.com/a/b.zip"'), ['url'])
        self.assertEqual(self.rules('scripts/ops/test-x.ps1', "'https://huggingface.co/x'"), ['url'])

    def test_fake_hosts_pass(self):
        for u in ('http://127.0.0.1:8080/x', 'https://fake.test/a', 'https://example.invalid/a', 'http://localhost/',
                  'http://www.w3.org/2000/svg', 'https://a.b.example/', 'https://www.example.com/', 'http://[::1]:80/'):
            self.assertEqual(self.rules('scripts/test_x.py', u), [], u)

    def test_lookalikes_userinfo_and_other_schemes_are_found(self):
        for u in ('https://evilfake.test.com/', 'https://fake.test@evil.com/x', 'http://127.0.0.1@evil.com/',
                  'https://example.invalid@evil.com/', 'https://localhost:80@evil.com/', 'ftp://evil.com/a', 'wss://evil.com/s',
                  'ssh://git@github.com/a/b', 'git@github.com:a/b.git', 'http://localhost.evil.com/', 'http://127.0.0.1.evil.com/'):
            self.assertEqual(self.rules('scripts/test_x.py', u), ['url'], u)

    def test_network_calls_are_found(self):
        for line in ('Invoke-WebRequest $u', 'urllib.request.urlopen(u)', 'git fetch origin', 'pip install x', 'curl -O x',
                     'Start-BitsTransfer a b', 'gh pr list', 'cargo install cargo-deny', 'winget upgrade', 'ping evil.com',
                     'Test-Connection evil.com', 'New-Object Net.Sockets.TcpClient', 'certutil -urlcache -f x y', 'uv sync',
                     'git submodule update --init', 'git remote update', 'cargo build', 'cargo test', 'cargo metadata', 'cargo fetch',
                     'gh run list', 'gh auth login', 'gh workflow run', 'yarn add x', 'pnpm i', 'choco install x', 'scoop install x',
                     'socket.getaddrinfo(h, 80)', 'import ftplib', 'git -C x push'):
            self.assertEqual(self.rules('scripts/test_x.py', line), ['network'], line)

    def test_a_non_loopback_connect_is_found(self):
        self.assertEqual(self.rules('scripts/test_x.py', "socket.create_connection(('example.org', 80))"), ['connect'])
        self.assertEqual(self.rules('scripts/test_x.py', "s.connect(('evil.com', 80))"), ['connect'])
        self.assertEqual(self.rules('scripts/test_x.py', "socket.create_connection(('127.0.0.1', port))"), [])
        self.assertEqual(self.rules('scripts/test_x.py', "s.connect(('127.0.0.1', 80))"), [])

    def test_rust_clients_connects_and_commands(self):
        self.assertEqual(self.rules('crates/x/tests/a.rs', 'let r = reqwest::get(u);'), ['client'])
        self.assertEqual(self.rules('crates/x/tests/a.rs', 'let a = ureq::Agent::new();'), ['client'])
        self.assertEqual(self.rules('crates/x/tests/a.rs', 'TcpStream::connect("93.184.216.34:80")'), ['connect'])
        self.assertEqual(self.rules('crates/x/tests/a.rs', 'TcpStream::connect((Ipv4Addr::LOCALHOST, listen))'), [])
        self.assertEqual(self.rules('crates/x/tests/a.rs', 'Command::new("curl")'), ['network'])
        self.assertEqual(self.rules('crates/x/tests/a.rs', 'let p = "https://github.com/a/b";'), ['url'])

    def test_inline_rust_tests_are_scanned_but_production_code_is_not(self):
        src = ('fn get() { let a = ureq::Agent::new(); }\n'
               '#[cfg(test)]\nmod tests {\n    fn t() { let u = "https://api.github.com/x"; ureq::get(u); }\n}\n')
        found = [(n, r) for n, r, _ in scan('app/src/x.rs', src)]
        self.assertEqual(sorted(found), [(4, 'client'), (4, 'url')])
        self.assertEqual(scan('app/src/x.rs', 'fn get() { let a = ureq::Agent::new(); }\n'), [])

    def test_which_files_are_test_files(self):
        for name in ('scripts/test_a.py', 'scripts/ops/test-a.ps1', 'tests/hil/run.py', 'crates/x/tests/a.rs',
                     'app/src/foxglove/autostart/tests.rs', 'scripts/lab/mutation_run.py', 'scripts/ops/test-b.cmd'):
            self.assertTrue(is_test_file(name), name)
        for name in ('scripts/build-slot.ps1', 'tools/comfyui-install.ps1', 'crates/x/src/lib.rs', 'app/vendor/x/tests/a.rs'):
            self.assertFalse(is_test_file(name), name)

    def test_the_allow_list_is_keyed_on_the_line(self):
        files = [('scripts/test_a.py', 'cmd = "git push origin x"\nimport os\nos.system("git fetch origin")')]
        allowed = read_allowlist('scripts/test_a.py\tnetwork\t^cmd \ttext only\n')
        self.assertEqual(judge(files, allowed)[0], ['scripts/test_a.py:3 network: os.system("git fetch origin")'])
        self.assertEqual(judge([('scripts/test_a.py', 'cmd = "git push x"')], allowed), ([], [], []))
        stale = judge([('scripts/test_a.py', 'x = 1')], allowed)[1]
        self.assertEqual(stale, ['scripts/test_a.py network ^cmd'])

    def test_a_bad_allow_list_line_is_refused(self):
        with self.assertRaises(ValueError):
            read_allowlist('scripts/test_a.py\tnetwork\ttext only')

    def test_a_test_naming_the_install_script_must_set_test_mode(self):
        self.assertEqual(mentions_unguarded_tool('scripts/ops/test-x.ps1', "& tools/comfyui-install.ps1 -Apply"),
                         ['scripts/ops/test-x.ps1 comfyui-install.ps1'])
        self.assertEqual(mentions_unguarded_tool('scripts/ops/test-x.ps1', "$env:FOXGLOVE_TEST_MODE='1'; tools/comfyui-install.ps1"), [])


if __name__ == '__main__':
    unittest.main()
