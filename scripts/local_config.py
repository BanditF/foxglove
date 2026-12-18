"""This PC's values for the dev tooling, in one place (platform-fit audit, 2026-10-26).

The scripts used to bake in this PC's keyboard serials and paths. They now ask here. Each
value comes from the first of these that has it:
1. an environment variable (`FOXGLOVE_LEFT_SERIAL`, ...: see ENV below);
2. `tools/local.toml`, looked for in `FOXGLOVE_LOCAL_TOML`, then the checkout's own `tools/`,
   then the workspace's `tools/` (the folder holding the main checkout, e.g.
   `<workspace>\\tools\\local.toml`);
3. the defaults below: this PC's keyboard serials, and folders worked out from where the
   checkout is (the workspace is the folder holding the main checkout), so nothing changes
   here without the file (`[identity]` is off unless a local.toml or the environment turns
   it on). An empty folder in a local.toml counts as unset.

`tools/local.example.toml` lists every key. From a shell:
    python scripts/local_config.py get worktrees.root
    python scripts/local_config.py show
"""
import os
from pathlib import Path
import subprocess
import sys
import tomllib

# This PC's values: the defaults when nothing else says otherwise. The empty folders are
# worked out by folder_defaults().
DEFAULTS = {
    'keyboard': {
        'left_serial': '1E89EF085AA8A635',
        'right_serial': '35B4541F78DE9CF8',
    },
    'flash': {
        'rollback': '',
    },
    'workspace': {
        'root': '',
    },
    'worktrees': {
        'root': '',
    },
    # The one exception: off by default, so the repo, CI and other PCs build without identity.
    # app/build.rs reads the same keys (app/src/foxglove/identity_build.rs, #179).
    'identity': {
        'sparse': False,
        'publisher': '',
    },
}

# Folder keys: an empty value counts as unset.
FOLDERS = (('flash', 'rollback'), ('workspace', 'root'), ('worktrees', 'root'))

# Environment variables that override a key.
ENV = {
    'FOXGLOVE_LEFT_SERIAL': ('keyboard', 'left_serial'),
    'FOXGLOVE_RIGHT_SERIAL': ('keyboard', 'right_serial'),
    'FOXGLOVE_ROLLBACK': ('flash', 'rollback'),
    'FOXGLOVE_WORKSPACE': ('workspace', 'root'),
    'FOXGLOVE_WORKTREES': ('worktrees', 'root'),
    'FOXGLOVE_SPARSE_IDENTITY': ('identity', 'sparse'),
    'FOXGLOVE_IDENTITY_PUBLISHER': ('identity', 'publisher'),
}

REPO = Path(__file__).resolve().parent.parent


def workspace_of(repo=REPO):
    """The folder holding the main checkout (git's common dir's parent's parent), or None.
    Asks git; when git can't answer (not on PATH, "dubious ownership"), reads .git itself."""
    try:
        out = subprocess.run(
            ['git', '-C', str(repo), 'rev-parse', '--path-format=absolute', '--git-common-dir'],
            capture_output=True, text=True, timeout=10, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    except (OSError, subprocess.SubprocessError):
        out = None
    if out and out.returncode == 0 and out.stdout.strip():
        common = Path(out.stdout.strip())
    else:
        common = common_dir_from_files(repo)
    return common.parent.parent if common else None


def common_dir_from_files(repo):
    """The main checkout's .git folder, without git: `.git` itself, or for a linked worktree
    what its `gitdir:` and that folder's `commondir` file name. None if neither says."""
    dot = Path(repo) / '.git'
    if dot.is_dir():
        return dot
    try:
        line = dot.read_text(encoding='utf-8').strip()
        if not line.startswith('gitdir:'):
            return None
        gitdir = Path(repo) / line[len('gitdir:'):].strip()
        common = (gitdir / 'commondir').read_text(encoding='utf-8').strip()
    except (OSError, UnicodeError):
        return None
    found = Path(os.path.normpath(gitdir / common))
    return found if found.name == '.git' and found.is_dir() else None


def candidates(env=os.environ, repo=REPO, workspace=None):
    """Where tools/local.toml may be, in order. Lazy: git is asked for the workspace only when
    the earlier places have no file."""
    if env.get('FOXGLOVE_LOCAL_TOML'):
        yield Path(env['FOXGLOVE_LOCAL_TOML'])
    yield repo / 'tools' / 'local.toml'
    ws = workspace if workspace is not None else workspace_of(repo)
    if ws:
        yield Path(ws) / 'tools' / 'local.toml'


def folder_defaults(workspace=None, repo=REPO):
    """The folder defaults, under the folder holding the main checkout. Raises rather than
    guess: a wrong rollback folder would be named in the flasher's rescue messages."""
    ws = workspace or workspace_of(repo)
    if not ws:
        raise RuntimeError(
            f"can't find the main checkout from {repo} (git didn't answer and .git doesn't say). "
            'Set FOXGLOVE_WORKSPACE, FOXGLOVE_WORKTREES and FOXGLOVE_ROLLBACK, or the same keys '
            'in tools/local.toml (see tools/local.example.toml).')
    ws = Path(ws)
    return {('flash', 'rollback'): str(ws / 'firmware-358c3d0' / 'firmware'),
            ('workspace', 'root'): str(ws),
            ('worktrees', 'root'): str(ws / 'worktrees')}


def merge(base, over):
    out = {k: dict(v) for k, v in base.items()}
    for section, values in over.items():
        if isinstance(values, dict):
            out.setdefault(section, {}).update(values)
    return out


def load(env=os.environ, files=None):
    """The values: defaults, then the first tools/local.toml found, then the environment."""
    config = merge(DEFAULTS, {})
    for path in (files if files is not None else candidates(env)):
        if path.is_file():
            with open(path, 'rb') as f:
                over = tomllib.load(f)
            for section, key in FOLDERS:
                if isinstance(over.get(section), dict) and over[section].get(key) == '':
                    del over[section][key]
            config = merge(config, over)
            break
    for var, (section, key) in ENV.items():
        if env.get(var, '').strip():
            config.setdefault(section, {})[key] = env[var].strip()
    unset = [(s, k) for s, k in FOLDERS if not config[s][k]]
    if unset:
        found = folder_defaults()
        for section, key in unset:
            config[section][key] = found[section, key]
    # As build.rs: the variable is on only as "1" (any other value, e.g. "0", is off).
    sparse = config['identity']['sparse']
    if isinstance(sparse, str):
        config['identity']['sparse'] = sparse == '1'
    return config


def get(dotted, env=os.environ, files=None):
    section, key = dotted.split('.', 1)
    return load(env, files)[section][key]


def serials(env=os.environ, files=None):
    """{serial: half}, as the flasher wants them. Refuses serials that aren't plain letters
    and digits, or the same for both halves (as foxglove-lab ignores them)."""
    k = load(env, files)['keyboard']
    left, right = str(k['left_serial']), str(k['right_serial'])
    for name, value in (('left_serial', left), ('right_serial', right)):
        if not value or not value.isascii() or not value.isalnum():
            raise ValueError(f'keyboard.{name} must be letters and digits, not {value!r}')
    if left.upper() == right.upper():
        raise ValueError('keyboard.left_serial and right_serial are the same')
    return {left: 'left', right: 'right'}


def main(argv):
    try:
        return run(argv)
    except RuntimeError as e:
        print(f'local_config: {e}', file=sys.stderr)
        return 1


def run(argv):
    if len(argv) == 3 and argv[1] == 'get':
        print(get(argv[2]))
        return 0
    if len(argv) == 2 and argv[1] == 'show':
        for section, values in load().items():
            for key, value in values.items():
                print(f'{section}.{key} = {value}')
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == '__main__':
    sys.exit(main(sys.argv))
