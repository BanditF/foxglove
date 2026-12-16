# MIT. Path filter for the gate stage 'hub: build without lab switches' (#1831).
#
# That stage rebuilds and tests the hub crates with --no-default-features (about 2 to 6 minutes). It
# only has something to say when the diff touches code the `lab-switches` feature gates, so check.ps1
# runs it per PR only then; the weekly janitor (scripts/ops/weekly-repo-janitor.ps1) always runs it.
#
#   python scripts/feature_off_filter.py            prints "RUN: <why>" or "SKIP: <why>" (always exit 0)
#
# The rule (conservative; any one of these runs the stage):
#   1. FOXGLOVE_FULL_GATE is set.
#   2. There is no origin/main to diff against, or the diff is empty or cannot be read.
#   3. A changed path is one of ALWAYS_RUN: check.ps1, this filter, the stage script, the installer
#      build script, Cargo.lock, the root Cargo.toml, rust-toolchain.toml, .cargo/config*.
#   4. A changed path is the Cargo.toml of one of the six hub crates (HUB_CRATES).
#   5. A changed .rs or Cargo.toml file mentions `lab-switches`, in its new text or in the text at the
#      merge base (so removing the last cfg from a file still runs it). This covers every
#      cfg(feature = "lab-switches") / cfg(not(feature = ...)) site and every feature table.
# Docs, Markdown, python, other scripts and ungated Rust files skip it.
import os
import re
import subprocess
import sys

HUB_CRATES = ('hideout', 'hideout-registry', 'hideout-router', 'hideout-services', 'hideout-shell', 'hideout-supervisor')
ALWAYS_RUN = (
    'scripts/check.ps1',
    'scripts/feature_off_filter.py',
    'scripts/hub-feature-off.ps1',
    'scripts/build-hideout-installer.ps1',
    'Cargo.lock',
    'Cargo.toml',
    'rust-toolchain.toml',
)
GATED_TEXT = re.compile(r'lab-switches')
GATED_FILE = re.compile(r'(\.rs|(^|/)Cargo\.toml)$')


def hub_manifests():
    return {'crates/%s/Cargo.toml' % c for c in HUB_CRATES}


def decide(changed, read_new, read_base, full_gate=False):
    """changed: repo-relative paths with / separators. read_new/read_base(path) -> text or None.
    Returns (run, reason)."""
    if full_gate:
        return True, 'FOXGLOVE_FULL_GATE is set'
    changed = [c for c in changed if c]
    if not changed:
        return True, 'no diff to judge (running to be safe)'
    manifests = hub_manifests()
    for p in changed:
        if p in ALWAYS_RUN or p.startswith('.cargo/config'):
            return True, '%s changed (gate or build config)' % p
        if p in manifests:
            return True, '%s changed (hub crate feature table)' % p
    for p in changed:
        if not GATED_FILE.search(p):
            continue
        for text in (read_new(p), read_base(p)):
            if text and GATED_TEXT.search(text):
                return True, '%s has lab-switches code' % p
    return False, 'no lab-switches code, hub Cargo.toml, Cargo.lock or gate script in the diff (FOXGLOVE_FULL_GATE=1 forces it)'


def _git(*args):
    r = subprocess.run(('git',) + args, capture_output=True, text=True, encoding='utf-8', errors='replace', creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    return r.stdout if r.returncode == 0 else None


def changed_files():
    base = _git('merge-base', 'HEAD', 'origin/main')
    if not base or not base.strip():
        return None, None
    base = base.strip()
    out = []
    for args in (('diff', '--name-only', base, 'HEAD'), ('diff', '--name-only', 'HEAD'), ('ls-files', '--others', '--exclude-standard')):
        text = _git(*args)
        if text is None:
            return None, None
        out += text.splitlines()
    return sorted({p.replace('\\', '/') for p in out if p}), base


def main():
    full = bool(os.environ.get('FOXGLOVE_FULL_GATE'))
    changed, base = changed_files()
    if changed is None:
        run, why = (True, 'FOXGLOVE_FULL_GATE is set') if full else (True, 'no merge base with origin/main (running to be safe)')
    else:
        def read_new(p):
            try:
                with open(p, encoding='utf-8', errors='replace') as f:
                    return f.read()
            except OSError:
                return None
        run, why = decide(changed, read_new, lambda p: _git('show', '%s:%s' % (base, p)), full)
    print('%s: %s' % ('RUN' if run else 'SKIP', why))
    return 0


if __name__ == '__main__':
    sys.exit(main())
