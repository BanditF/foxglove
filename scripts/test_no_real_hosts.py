"""Tests never touch a real host (#1855, after a mutation check fetched the real ComfyUI archive).

Every test and mutation script is read, not run. It fails here when a test script
  - names a real host in a URL (anything but loopback, the reserved .invalid/.test/.example names and
    the XML namespace hosts), or
  - makes, or could make, a network call: a download, an HTTP client, curl, BITS, a git fetch/push,
    a package manager, gh, winget, cargo install/fetch.
Rust tests are checked for HTTP client crates and for a connect that is not to loopback; a URL in a Rust
test is data (a pin or a catalog under test) and reaches nothing by itself.
A justified use is listed in scripts/test_real_hosts_allowlist.txt (path, rule, why; tab separated). An entry
that no longer matches fails too, so the list cannot go stale. Scripts that really run a downloader do it
under the guard in scripts/ops/test-guard.ps1 (FOXGLOVE_TEST_MODE=1, a fake host, a fake downloader).

    python -m unittest scripts/test_no_real_hosts.py
"""
import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ALLOWLIST = Path(__file__).with_name('test_real_hosts_allowlist.txt')

URL = re.compile(r'https?://([A-Za-z0-9][A-Za-z0-9.-]*)')
FAKE_HOST = re.compile(r'(^|\.)(invalid|test|example|localhost)$|^(localhost|127\.\d+\.\d+\.\d+|example\.(com|org|net)'
                       r'|www\.w3\.org|schemas\.microsoft\.com|schemas\.openxmlformats\.org|purl\.org)$')
NETWORK = re.compile(
    r'Invoke-WebRequest|Invoke-RestMethod|\biwr\b|\birm\b|\bcurl\b|\bwget\b|WebClient|HttpWebRequest|HttpClient|'
    r'Start-BitsTransfer|\bbitsadmin\b|urllib\.request|urlopen|\brequests\.(get|post|put|head|session)|http\.client|'
    r'\bhttpx\b|\baiohttp\b|\bgit\s+(-C\s+\S+\s+)?(fetch|clone|pull|push|ls-remote)\b|\bpip3?\s+(install|download)\b|'
    r'\bnpm\s+(install|ci)\b|\bnpx\b|\bwinget\b|\bcargo\s+(install|fetch|update|publish)\b|\bgh\s+(api|pr|issue|release|repo)\b|'
    r'fetch\(|XMLHttpRequest|nslookup|Resolve-DnsName|Test-NetConnection')
CONNECT = re.compile(r'create_connection|socket\.connect|\.connect_ex\(')
LOCAL = re.compile(r'127\.0\.0\.1|localhost|LOCALHOST|::1', re.I)
RUST_CLIENT = re.compile(r'\b(reqwest|ureq|isahc|attohttpc|surf|hyper_util|curl|minreq)::|use (reqwest|ureq|isahc|attohttpc|minreq)\b')
RUST_CONNECT = re.compile(r'TcpStream::connect|\.send_to\(|to_socket_addrs')
RUST_LOCAL = re.compile(r'LOCALHOST|127\.0\.0\.1|localhost|Ipv4Addr::new\(127')


def is_test_file(name):
    p = Path(name)
    parts = p.parts
    if 'vendor' in parts or p.suffix not in ('.py', '.ps1', '.psm1', '.sh', '.js', '.mjs', '.cjs', '.ts', '.rs'):
        return False
    base = p.name
    return (base.startswith(('test_', 'test-')) or 'mutat' in base.lower() or base == 'tests.rs'
            or 'tests' in parts[:-1])


def scan(name, text):
    """[(line number, rule)] for one test file."""
    found = []
    rust = name.endswith('.rs')
    for number, line in enumerate(text.splitlines(), 1):
        if rust:
            if RUST_CLIENT.search(line):
                found.append((number, 'client'))
            if RUST_CONNECT.search(line) and not RUST_LOCAL.search(line):
                found.append((number, 'connect'))
            continue
        for m in URL.finditer(line):
            if not FAKE_HOST.search(m.group(1).lower()):
                found.append((number, 'url'))
        if NETWORK.search(line):
            found.append((number, 'network'))
        if CONNECT.search(line) and not LOCAL.search(line):
            found.append((number, 'connect'))
    return found


def read_allowlist(text):
    allowed = {}
    for raw in text.splitlines():
        if not raw.strip() or raw.startswith('#'):
            continue
        parts = [x.strip() for x in raw.split('\t')]
        if len(parts) != 3 or not all(parts):
            raise ValueError(f'allow-list line needs path, rule and why separated by tabs: {raw!r}')
        allowed[(parts[0], parts[1])] = parts[2]
    return allowed


def judge(files, allowed):
    """(wrong, stale): the unlisted findings, and the listed (path, rule) pairs that found nothing."""
    wrong, hit = [], set()
    names = set()
    for name, text in files:
        names.add(name)
        for number, rule in scan(name, text):
            if (name, rule) in allowed:
                hit.add((name, rule))
            else:
                wrong.append(f'{name}:{number} {rule}')
    stale = sorted(f'{n} {r}' for (n, r) in allowed if (n, r) not in hit)
    return wrong, stale


def sources():
    out = subprocess.run(['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard'],
                         cwd=ROOT, check=True, capture_output=True, timeout=60,
                         creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout
    for name in filter(None, out.decode('utf-8').split('\0')):
        path = ROOT / name
        if is_test_file(name) and path.is_file() and path != Path(__file__).resolve():
            yield name, path.read_text(encoding='utf-8', errors='replace')


ADVICE = ('a test never reaches a real host: use a fake (fake.test, loopback, .invalid), a stub exe or a fake downloader '
          'under scripts/ops/test-guard.ps1; a use that is only text or goes to a stub is listed with its reason in '
          'scripts/test_real_hosts_allowlist.txt')


class NoRealHosts(unittest.TestCase):
    def test_repo(self):
        allowed = read_allowlist(ALLOWLIST.read_text(encoding='utf-8'))
        wrong, stale = judge(sources(), allowed)
        self.assertEqual(wrong, [], ADVICE)
        self.assertEqual(stale, [], 'listed in test_real_hosts_allowlist.txt but no longer in that file')


class Rules(unittest.TestCase):
    def rules(self, name, text):
        return sorted({rule for _, rule in scan(name, text)})

    def test_a_real_host_url_is_found(self):
        self.assertEqual(self.rules('scripts/test_x.py', 'u = "https://codeload.github.com/a/b.zip"'), ['url'])
        self.assertEqual(self.rules('scripts/ops/test-x.ps1', "'https://huggingface.co/x'"), ['url'])

    def test_fake_hosts_pass(self):
        for u in ('http://127.0.0.1:8080/x', 'https://fake.test/a', 'https://example.invalid/a', 'http://localhost/',
                  'http://www.w3.org/2000/svg', 'https://a.b.example/'):
            self.assertEqual(self.rules('scripts/test_x.py', u), [], u)
        self.assertEqual(self.rules('scripts/test_x.py', 'https://evilfake.test.com/'), ['url'])

    def test_network_calls_are_found(self):
        for line in ('Invoke-WebRequest $u', 'urllib.request.urlopen(u)', 'git fetch origin', 'pip install x', 'curl -O x',
                     'Start-BitsTransfer a b', 'gh pr list', 'cargo install cargo-deny', 'winget upgrade'):
            self.assertEqual(self.rules('scripts/test_x.py', line), ['network'], line)

    def test_a_non_loopback_connect_is_found(self):
        self.assertEqual(self.rules('scripts/test_x.py', "socket.create_connection(('example.org', 80))"), ['connect'])
        self.assertEqual(self.rules('scripts/test_x.py', "socket.create_connection(('127.0.0.1', port))"), [])

    def test_rust_clients_and_connects(self):
        self.assertEqual(self.rules('crates/x/tests/a.rs', 'let r = reqwest::get(u);'), ['client'])
        self.assertEqual(self.rules('crates/x/tests/a.rs', 'TcpStream::connect("93.184.216.34:80")'), ['connect'])
        self.assertEqual(self.rules('crates/x/tests/a.rs', 'TcpStream::connect((Ipv4Addr::LOCALHOST, listen))'), [])
        self.assertEqual(self.rules('crates/x/tests/a.rs', 'let p = "https://github.com/a/b";'), [])

    def test_which_files_are_test_files(self):
        for name in ('scripts/test_a.py', 'scripts/ops/test-a.ps1', 'tests/hil/run.py', 'crates/x/tests/a.rs',
                     'app/src/foxglove/autostart/tests.rs', 'scripts/lab/mutation_run.py'):
            self.assertTrue(is_test_file(name), name)
        for name in ('scripts/build-slot.ps1', 'tools/comfyui-install.ps1', 'crates/x/src/lib.rs', 'app/vendor/x/tests/a.rs'):
            self.assertFalse(is_test_file(name), name)

    def test_the_allow_list_is_judged(self):
        files = [('scripts/test_a.py', 'git push origin x')]
        self.assertEqual(judge(files, {})[0], ['scripts/test_a.py:1 network'])
        self.assertEqual(judge(files, {('scripts/test_a.py', 'network'): 'text only'}), ([], []))
        self.assertEqual(judge([('scripts/test_a.py', 'x = 1')], {('scripts/test_a.py', 'network'): 'text only'})[1],
                         ['scripts/test_a.py network'])

    def test_a_bad_allow_list_line_is_refused(self):
        with self.assertRaises(ValueError):
            read_allowlist('scripts/test_a.py\tnetwork')


if __name__ == '__main__':
    unittest.main()
