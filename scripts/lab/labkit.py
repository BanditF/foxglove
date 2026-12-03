"""Shared pieces for the app-level board checks in scripts/lab (stdlib only, Windows).

Every check runs a Foxglove lab build (LAB_BUILD_COMMAND, #1449) on a temp FOXGLOVE_CONFIG_DIR; the
user's real settings are never touched. Whatever Foxglove the user had running is stopped first and
started again after, by path.
"""
import atexit, ctypes, json, os, re, shutil, stat, subprocess, sys, tempfile, time
from contextlib import contextmanager
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.append(str(REPO / 'scripts'))
import appdata_redirect  # noqa: E402  (#894, shared with the flasher)
import foxglove_build_mark  # noqa: E402  (#1449: a lab build is never the user's app)
sys.path.insert(0, str(Path(__file__).resolve().parent))
import lab_env
import realdesk  # noqa: E402  (what a lab app is started with, #1528)

# Absolute even when CARGO_TARGET_DIR is relative: it is relative to the repository root, as cargo
# runs there (#618: a relative tool path crashed overlay_tray's lab cases).
TARGET = REPO / os.environ.get('CARGO_TARGET_DIR', 'target')
REAL_CONFIG = Path(os.environ['APPDATA']) / 'Foxglove' / 'config'
REAL_STORE = Path(os.environ['APPDATA']) / 'Foxglove' / 'foxglove.toml'

# The app a lab case starts (#1449): a lab build, made from the repo root with this command, which
# puts it at LAB_APP. No other build has the pipe's lab rule.
LAB_BUILD_COMMAND = ('cargo build --release --manifest-path app/Cargo.toml --features lab-hooks '
                     '--target-dir app/target/lab')
LAB_APP = REPO / 'app' / 'target' / 'lab' / 'release' / 'foxglove.exe'
# What a lab build in a lab run gives an outside tool beyond the permissions that read freely: the
# same list as LAB_PERMISSIONS in app/src/foxglove/pipe_run.rs. A case that needs more adds it in
# both; scripts/test_lab_permissions.py holds the two lists and the scripts' asks together.
LAB_PERMISSIONS = ('devices.read', 'facts.read:*', 'facts.read:mic.*', 'audio.inputs.read',
                   'audio.inputs.mute', 'lighting.write', 'art.write', 'app.windows')
# Asked only so a case can check what an outside tool is refused: connect() does not end a case
# over one of these not being given.
LAB_REFUSED = ('secrets',)


def tool(path, flag='--lab', kind='file'):
    """`path` (a build, a tool or a folder the lab runs) as an absolute path: relative paths are
    taken from the repository root, whatever the caller's working directory (#618: release-test.ps1
    passed `--lab target/release/foxglove-lab.exe`, and starting it from a child with another cwd
    raised FileNotFoundError mid-run, so the later cases never ran). Raises ValueError naming the
    flag when it isn't there."""
    p = Path(path)
    if not p.is_absolute():
        p = REPO / p
    p = Path(os.path.normpath(p))
    ok = p.is_dir() if kind == 'dir' else p.is_file()
    if not ok:
        what = 'folder' if kind == 'dir' else 'file'
        raise ValueError(f'{flag} {path}: no such {what} ({p}; relative paths are from the repo root {REPO})')
    return p


def tool_arg(flag, kind='file'):
    """An argparse `type=` for `flag` through tool(): a missing path stops the script before
    anything runs, with argparse's exit 2 (BLOCKED) and the error naming the flag."""
    import argparse

    def parse(value):
        try:
            return tool(value, flag, kind)
        except ValueError as e:
            raise argparse.ArgumentTypeError(str(e)) from None
    parse.__name__ = flag.lstrip('-')
    return parse


def utf8(stream):
    """`stream` writing UTF-8 (unencodable text replaced, never raised): a piped or redirected
    console stream on Windows is cp1252, and a "→" in a log line crashed the checks (#618)."""
    try:
        stream.reconfigure(encoding='utf-8', errors='replace')
    except (AttributeError, ValueError):  # not a TextIOWrapper, or already closed
        pass
    return stream


utf8(sys.stdout)
utf8(sys.stderr)


PS_TIMEOUT_S = 60


def ps(script, timeout=PS_TIMEOUT_S):
    """A PowerShell snippet's output, decoded as the UTF-8 it is told to write. One still running
    after `timeout` seconds is ended and raises subprocess.TimeoutExpired: no empty answer that
    would read as "nothing is running"."""
    script = '[Console]::OutputEncoding = [Text.Encoding]::UTF8; ' + script
    return subprocess.run(['powershell', '-NoProfile', '-Command', script], capture_output=True, text=True,
                          encoding='utf-8', errors='replace', timeout=timeout, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout


def locked():
    """A locked PC sends keys to the secure desktop: no global hotkey fires."""
    return not ctypes.windll.user32.OpenInputDesktop(0, False, 0x0100)


def away(lab):
    """Why Foxglove is away on this PC now (#410: the session locked or the display off), or None:
    `foxglove-lab away`, which reads the display state as the app does (GUID_CONSOLE_DISPLAY_STATE).
    Away, the app hands the Info screen back and, since #683, holds display changes until the PC is
    back, so the display-change cases can't run (#678). Without the lab's answer, the lock alone."""
    try:
        r = subprocess.run([str(lab), 'away'], capture_output=True, text=True, encoding='utf-8',
                           errors='replace', timeout=20, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        return json.loads(r.stdout)['away']
    except (OSError, subprocess.TimeoutExpired, ValueError, KeyError, TypeError):
        return 'the PC is locked' if locked() else None


# The harness's own input (#618). Some lab steps make Windows see input: foxglove-lab's key presses
# through the keyboard (D7 05 positions, INVOKE, the typing sink) and these scripts' tray clicks and
# window posts. GetLastInputInfo can't tell them from the user's, so the "the user is working" gate
# (PC idle >= 2 min before a soak or a typing step) stopped the lab's own later steps. Every
# injection is recorded here, by foxglove-lab and labkit alike, one line each:
#     <start> <end> <the user's last input before it, or -> <what>     (Unix seconds)
# The rule: input from the injection's start (less 0.1 s) to 2 s after its end is the harness's.
# When the PC's last input falls in such a window, the user's last input is the one recorded when
# that injection began. Any other input, before or after, is the user's and still blocks.
INJECTIONS = Path(os.environ.get('FOXGLOVE_LAB_INJECTIONS') or
                  Path(os.environ.get('LOCALAPPDATA', tempfile.gettempdir())) / 'Foxglove' / 'lab-injections.log')
# #894: from a packaged app's shell the log lands in that app's copy; said once a run.
INJECTIONS_NOTICE = appdata_redirect.Notice("the lab's injection log")
HARNESS_AFTER = 2.0
HARNESS_BEFORE = 0.1
KEEP = 3600  # records older than an hour are dropped when the file is rewritten


def last_input():
    """When this PC last had keyboard or mouse input (Unix seconds; GetLastInputInfo), or None."""
    if not hasattr(ctypes, 'windll'):
        return None

    class LASTINPUTINFO(ctypes.Structure):
        _fields_ = [('cbSize', ctypes.c_uint), ('dwTime', ctypes.c_uint)]
    info = LASTINPUTINFO(ctypes.sizeof(LASTINPUTINFO), 0)
    if not ctypes.windll.user32.GetLastInputInfo(ctypes.byref(info)):
        return None
    ago = ((ctypes.windll.kernel32.GetTickCount() - info.dwTime) & 0xFFFFFFFF) / 1000.0
    return time.time() - ago


def _line(start, end, before, what):
    return f"{start:.3f} {end:.3f} {'-' if before is None else f'{before:.3f}'} {what.replace(chr(10), ' ')}\n"


def injections(path=None):
    """The recorded injections, oldest first: [(start, end, user_last or None, what)]."""
    try:
        text = Path(path or INJECTIONS).read_text(encoding='utf-8', errors='replace')
    except OSError:
        return []
    out = []
    for line in text.splitlines():
        parts = line.split(' ', 3)
        try:
            out.append((float(parts[0]), float(parts[1]), None if parts[2] == '-' else float(parts[2]),
                        parts[3] if len(parts) > 3 else ''))
        except (IndexError, ValueError):
            continue
    return out


def user_last_input(raw, records):
    """The user's last input given the PC's (`raw`) and the harness's `records`, by the rule
    above: (when or None, the injection it was discounted for or None)."""
    if raw is None:
        return None, None
    for r in reversed(records):  # newest first
        start, end, before, _ = r
        if start - HARNESS_BEFORE <= raw <= end + HARNESS_AFTER:
            return before, r
    return raw, None


def user_idle(now=None, raw=None, path=None):
    """Seconds since the user's own last input (the harness's left out) and the injection
    discounted (or None). (None, None) when Windows can't say."""
    now = time.time() if now is None else now
    raw = last_input() if raw is None else raw
    when, r = user_last_input(raw, injections(path))
    if when is None:
        # Nothing known before that injection: idle since it began, the cautious reading.
        return (None, None) if r is None else (now - r[0], r)
    return now - when, r


def record_injection(start, end, before, what, path=None):
    """Appends one injection record (and drops those older than KEEP once the file passes 64 KiB)."""
    path = Path(path or INJECTIONS)
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.exists() and path.stat().st_size > 64 * 1024:
            keep = [r for r in injections(path) if r[1] >= time.time() - KEEP]
            path.write_text(''.join(_line(*r) for r in keep), encoding='utf-8')
        with open(path, 'a', encoding='utf-8') as f:
            f.write(_line(start, end, before, what))
        INJECTIONS_NOTICE.after_write(path, sys.stdout)
    except OSError as e:
        print(f'  (could not record the injection in {path}: {e})', flush=True)


@contextmanager
def injecting(what, path=None):
    """Records the input made inside the block as the harness's (the rule above). The block holds
    the real desktop (realdesk): one lab run's input at a time."""
    with realdesk.real_desktop(what):
        before, _ = user_last_input(last_input(), injections(path))
        start = time.time()
        try:
            yield
        finally:
            record_injection(start, time.time(), before, what, path)


def require_user_idle(seconds):
    """Exit 2 (BLOCKED) when the user had input within `seconds` (the harness's own left out)."""
    idle, r = user_idle()
    if idle is not None and idle < seconds:
        print(f'BLOCKED: the PC had user input {idle:.0f} s ago (needs {seconds:.0f} s idle)', flush=True)
        print('RESULT BLOCKED', flush=True)
        sys.exit(2)
    note = f" (later input was the harness's: {r[3]})" if r else ''
    print(f'user idle: {"unknown" if idle is None else f"{idle:.0f} s"}{note}', flush=True)


def remembered_keyboard(store_text):
    """The `[connection.last]` table of a settings store (the keyboard the overlay connects to by
    itself on start, last_device.rs) as TOML text for a temp store, or '' when there is none.
    Without it a test app's overlay never connects: it draws no keys, so with Settings focused
    it has nothing to take the mouse over (#549), and before #618's fix closing Settings quit it."""
    import tomllib
    try:
        last = tomllib.loads(store_text).get('connection', {}).get('last')
    except tomllib.TOMLDecodeError:
        return ''
    if not isinstance(last, dict) or not {'vid', 'pid', 'transport', 'id'} <= set(last):
        return ''
    return (f"\n[connection.last]\nid = {json.dumps(str(last['id']))}\npid = {int(last['pid'])}\n"
            f"transport = {json.dumps(str(last['transport']))}\nvid = {int(last['vid'])}\n")


def users_keyboard():
    """remembered_keyboard() of the user's own store (read only)."""
    try:
        return remembered_keyboard(REAL_STORE.read_text(encoding='utf-8', errors='replace'))
    except OSError:
        return ''


_temp_folders = []
# What follows one of these words is a secret: the feed's pairing token, a wallpaper's ticket, a password.
_SECRET = re.compile(rb'(?i)(?:token|ticket|password|secret)\\?["\']?\s*[=:]\s*\\?["\']?([A-Za-z0-9+/_\-]{12,})')


def temp_folder(prefix):
    """A new folder under %TEMP% for this run, removed when the script ends, also after a failed
    check or an exception. A script that is killed leaves it."""
    folder = Path(tempfile.mkdtemp(prefix=prefix))
    if not _temp_folders:
        atexit.register(remove_temp_folders)  # what a script registers later runs before this
    _temp_folders.append(folder)
    return folder


def _is_link(path):
    """A symbolic link or a junction: what it leads to may be outside the folder."""
    if os.path.islink(path):
        return True
    tag = getattr(os.lstat(path), 'st_reparse_tag', 0)
    return bool(tag) and tag == getattr(stat, 'IO_REPARSE_TAG_MOUNT_POINT', None)


def _listing(folder):
    """(the files under `folder`, the links), without following a link. A folder that can't be
    listed is an OSError."""
    files, links, todo = [], [], [folder]
    while todo:
        with os.scandir(todo.pop()) as entries:
            for entry in entries:
                path = Path(entry.path)
                if _is_link(path):
                    links.append(path)
                elif entry.is_dir(follow_symlinks=False):
                    todo.append(path)
                else:
                    files.append(path)
    return sorted(files), sorted(links)


def _evidence(folder, files):
    """Those of `files` (all in a case's temp folder) that a failed check is read from: logs (the
    app's, a plugin's), panel dumps, foxglove-lab report folders, captures (also of a run that
    stopped before its report.json), the kept picture a slot read judges and the UI tree. Never a
    settings file."""
    logs = folder / 'config' / 'logs'
    reports = {f.parent for f in files if f.name == 'report.json'}
    for f in files:
        here, suffix = f.parent, f.suffix.lower()
        if suffix in ('.toml', '.studio'):
            continue
        within = f.relative_to(folder).parts[:-1]
        # Not the pictures that came with a stand-in wallpaper or an installed plugin.
        capture = suffix == '.png' and 'wallpaper_engine' not in within and within[:2] != ('config', 'plugins')
        if (capture or reports.intersection((here, *here.parents)) or logs in (here, *here.parents)
                or suffix in ('.log', '.pbm') or f.name == 'uia-tree.json'
                or (here.name == 'art' and f.match('kept-*.bin'))):
            yield f


def _keep_evidence(folder):
    """Copies _evidence to lab-reports/<folder name>-kept, laid out as it was. Nothing is copied
    from outside the folder: links are not followed, and are said. A file holding a token or ticket
    (after its name, or a value out of the folder's settings) is not copied; those are returned.
    OSError: something was not listed (then nothing is copied), read or written, or is a hard
    link."""
    if _is_link(folder):
        raise OSError(f'it is a link: {folder}')
    files, links = _listing(folder)  # all of it, so that every settings file is read before a copy
    # A linked settings file is read for its secrets, as the app would read it; it is never copied.
    settings = [f for f in files + [link for link in links if link.is_file()]
                if f.suffix.lower() in ('.toml', '.json')]
    secrets = {s for f in settings for s in _SECRET.findall(f.read_bytes())}
    kept, held, copied = REPO / 'lab-reports' / f'{folder.name}-kept', [], 0
    if links:
        names = ", ".join(link.relative_to(folder).as_posix() for link in links)
        print(f'links in the temp folder, not followed or copied: {names}', flush=True)
    for f in _evidence(folder, files):
        name = f.relative_to(folder)
        if os.lstat(f).st_nlink > 1:
            raise OSError(f'a hard link, not copied: {name.as_posix()}')
        data = f.read_bytes()
        if _SECRET.search(data) or any(s in data for s in secrets):
            held.append(name.as_posix())
            continue
        (kept / name).parent.mkdir(parents=True, exist_ok=True)
        (kept / name).write_bytes(data)
        copied += 1
    if copied:
        print(f"the test run's logs, dumps and reports: {kept}", flush=True)
    return held


def remove_temp_folders(within=5.0):
    """Removes what temp_folder made (for a script that ends without atexit: os._exit), once its
    evidence is in lab-reports (_keep_evidence); a folder with any of it not copied stays whole.
    A process that has just ended may hold a file for a moment, so a failed removal is tried again
    for up to `within` seconds a folder; one that is still there then is said."""
    while _temp_folders:
        folder = _temp_folders.pop()
        if not folder.exists():
            continue
        try:
            held = _keep_evidence(folder)
        except OSError as e:
            print(f'temp folder kept, its evidence was not all copied: {folder} ({e})', flush=True)
            continue
        if held:
            print(f'temp folder kept, not copied because of a token or ticket: {folder} ({", ".join(held)})', flush=True)
            continue
        until = time.monotonic() + within
        while True:
            try:
                shutil.rmtree(folder)
            except OSError as e:  # also FileNotFoundError: something inside went during the removal
                if folder.exists():
                    if time.monotonic() < until:
                        time.sleep(0.2)
                        continue
                    print(f'temp folder left behind: {folder} ({e})', flush=True)
            break


def temp_config(prefix, store=''):
    """A temp config folder with the user's keymap metadata (so behaviors resolve) and `store` as
    its foxglove.toml; removed with the run (temp_folder)."""
    cfg = temp_folder(prefix) / 'config'
    cfg.mkdir()
    for k in REAL_CONFIG.glob('keymap-*.studio'):
        shutil.copy(k, cfg)
    (cfg / 'foxglove.toml').write_text('schema = 1\n' + store, encoding='utf-8')
    return cfg


def we_stand_in(we):
    """A stand-in Wallpaper Engine folder for a test app (#1519): copies of the wallpapers'
    manifests (foxglove.json, project.json, keyboard/) from `we`'s projects, an empty config.json
    and no program. A test app never reads the installed folder or runs its program; given this
    folder as FOXGLOVE_WALLPAPER_ENGINE_DIR it reads these copies and has nothing to run."""
    out = temp_folder('foxglove-we-stand-in-') / 'wallpaper_engine'
    projects = out / 'projects' / 'myprojects'
    projects.mkdir(parents=True)
    (out / 'config.json').write_text('{}', encoding='utf-8')
    for manifest in (Path(we) / 'projects' / 'myprojects').glob('*/foxglove.json'):
        to = projects / manifest.parent.name
        to.mkdir()
        shutil.copy(manifest, to)
        if (manifest.parent / 'project.json').is_file():
            shutil.copy(manifest.parent / 'project.json', to)
        if (manifest.parent / 'keyboard').is_dir():
            shutil.copytree(manifest.parent / 'keyboard', to / 'keyboard')
    return out


def require_app_ok():
    """Lab cases that launch Foxglove run only with On-call's OK (FOXGLOVE_APP_OK=1): exit 2
    (BLOCKED) otherwise, before anything starts."""
    if os.environ.get('FOXGLOVE_APP_OK') != '1':
        print('BLOCKED: this case launches Foxglove; On-call runs it with FOXGLOVE_APP_OK=1', flush=True)
        print('RESULT BLOCKED', flush=True)
        sys.exit(2)


def require_lab_build(exe):
    """A test app must be a lab build (#1449): only that build gives the scripts what they ask for.
    Exit 2 (BLOCKED) otherwise, before the user's Foxglove is stopped or anything starts. The file
    is only read, never run."""
    if not foxglove_build_mark.is_lab_file(exe):
        print(f'BLOCKED: {exe} is not a lab build, or cannot be read. Build one from the repo root '
              f'({LAB_BUILD_COMMAND}), then run this case with the app at {LAB_APP}', flush=True)
        print('RESULT BLOCKED', flush=True)
        sys.exit(2)


def require_release_build(exe):
    """The release-build case (#1449) starts only a new release build: one that says it is not a
    lab build, so it holds every device back from a lab run. Exit 2 (BLOCKED) otherwise, before the
    user's Foxglove is stopped or anything starts. The file is only read, never run."""
    try:
        why = foxglove_build_mark.release_problem(Path(exe).read_bytes())
    except OSError as e:
        why = f'it cannot be read ({e}). Check the path.'
    if why:
        print(f'BLOCKED: {exe} cannot be used as the release build: {why} Then run this case again.', flush=True)
        print('RESULT BLOCKED', flush=True)
        sys.exit(2)


REAL_MIC = 'FOXGLOVE_LAB_REAL_MIC'


def real_mic_ok():
    """Whether On-call set the microphone switch (FOXGLOVE_LAB_REAL_MIC=1, #1526). A lab Foxglove
    never changes a real volume or mute; with this switch (it reaches the test app through its
    environment) it may set the real default communications microphone's mute, nothing else."""
    return os.environ.get(REAL_MIC) == '1'


def require_real_mic():
    """Lab cases that mute and unmute the PC's real microphone run only with On-call's separate
    switch (FOXGLOVE_LAB_REAL_MIC=1, #1526): exit 2 (BLOCKED) otherwise, before anything is read,
    set or started."""
    if not real_mic_ok():
        print(f'BLOCKED: this case mutes and unmutes the real microphone; On-call runs it with {REAL_MIC}=1', flush=True)
        print('RESULT BLOCKED', flush=True)
        sys.exit(2)


REAL_KEYBOARD = lab_env.OPT_IN['real_keyboard']
REAL_LIGHTS = lab_env.OPT_IN['real_lights']


def real_keyboard_ok():
    """Whether On-call set the keyboard switch (FOXGLOVE_LAB_REAL_KEYBOARD=1, #1528). A lab
    Foxglove opens, writes and holds no keyboard; with this switch, and a case that asked for it
    (`App(..., real_keyboard=True)`), it uses the real one."""
    return os.environ.get(REAL_KEYBOARD) == '1'


def require_real_keyboard():
    """Lab cases that use the real keyboard (through the test app or the lab tool) run only with
    On-call's keyboard switch (#1528): exit 2 (BLOCKED) otherwise, before anything is read, set
    or started."""
    if not real_keyboard_ok():
        print(f'BLOCKED: this case uses the real keyboard; On-call runs it with {REAL_KEYBOARD}=1', flush=True)
        print('RESULT BLOCKED', flush=True)
        sys.exit(2)


def real_lights_ok():
    """Whether On-call set the lights switch (FOXGLOVE_LAB_REAL_LIGHTS=1, #1528). A lab Foxglove
    opens and changes no light of the PC or the case; with this switch, and a case that asked
    for it (`App(..., real_lights=True)`), it uses the real ones. It never opens the keyboard."""
    return os.environ.get(REAL_LIGHTS) == '1'


def require_real_lights():
    """Lab cases that change the PC's or the case's real lights run only with On-call's lights
    switch (#1528): exit 2 (BLOCKED) otherwise, before anything is read, set or started."""
    if not real_lights_ok():
        print(f"BLOCKED: this case changes the PC's real lights; On-call runs it with {REAL_LIGHTS}=1", flush=True)
        print('RESULT BLOCKED', flush=True)
        sys.exit(2)


# On-call's switches for the user's desktop (#1528): a lab Foxglove puts no window there, takes no
# foreground and adds no tray icon without them (app/src/foxglove/lab_run.rs). No switch lets it
# show a notification.
REAL_WINDOWS = lab_env.OPT_IN['real_windows']
REAL_TRAY = lab_env.OPT_IN['real_tray']


def real_windows_ok():
    """Whether On-call set the window switch (FOXGLOVE_LAB_REAL_WINDOWS=1, #1528). With it, and a
    case that asked for it (`App(..., real_windows=True)`), the lab Foxglove shows its overlay and
    Settings on the desktop and may take the foreground. It never adds the tray icon."""
    return os.environ.get(REAL_WINDOWS) == '1'


def require_real_windows():
    """Lab cases that need the app's windows on the desktop run only with On-call's window switch
    (#1528): exit 2 (BLOCKED) otherwise, before anything is read, set or started."""
    if not real_windows_ok():
        print(f"BLOCKED: this case puts Foxglove's windows on the desktop; On-call runs it with {REAL_WINDOWS}=1",
              flush=True)
        print('RESULT BLOCKED', flush=True)
        sys.exit(2)


def real_tray_ok():
    """Whether On-call set the tray switch (FOXGLOVE_LAB_REAL_TRAY=1, #1528). With it, and a case
    that asked for it (`App(..., real_tray=True)`), the lab Foxglove adds its tray icon. It never
    shows a window."""
    return os.environ.get(REAL_TRAY) == '1'


def require_real_tray():
    """Lab cases that need the app's tray icon run only with On-call's tray switch (#1528): exit 2
    (BLOCKED) otherwise, before anything is read, set or started."""
    if not real_tray_ok():
        print(f"BLOCKED: this case adds a Foxglove tray icon; On-call runs it with {REAL_TRAY}=1", flush=True)
        print('RESULT BLOCKED', flush=True)
        sys.exit(2)


# This run's own local API name (#1528): every lab app serves it and every lab client asks there,
# so nothing a case sends can reach the user's own Foxglove, and nothing of the user's reaches
# the lab app. The app refuses to serve the user's name in a lab run.
USER_PIPE = lab_env.user_pipe(os.environ.get('USERNAME', ''))
PIPE = lab_env.own_pipe(os.environ.get('USERNAME', ''))


def users_env():
    """This process's environment without any local API name: what the user's own Foxglove is
    started again with, so it serves its own name whatever this run, or the shell, had set. Nor
    does it count as a child of this run where the real desktop is concerned."""
    return {k: v for k, v in os.environ.items() if k.upper() not in ('FOXGLOVE_PIPE', realdesk.HELD)}


def say_if_possible(line):
    """Prints `line`; a failed print (a closed pipe, a character the output cannot write) is
    dropped. For what is said while the user's app is stopped: it must not end the restore."""
    try:
        print(line, flush=True)
    except (OSError, ValueError):
        pass


def without_lab_builds(paths):
    """`paths` without the lab builds (#1449): a lab build is never started again as the user's
    app. Each one left out is said."""
    keep = []
    for p in paths:
        if foxglove_build_mark.is_lab_file(p):
            say_if_possible(foxglove_build_mark.refusal(p))
        else:
            keep.append(p)
    return keep


def give_back(paths):
    """Starts the user's Foxglove again from `paths`, never from a lab build. Returns the paths
    it started."""
    started = without_lab_builds(paths)
    for p in started:
        # To the tray: giving the user's app back opens no window (#1528).
        subprocess.Popen([p, '--tray'], env=users_env(), creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    return started


def said_before_timeout(e):
    """The lines a PowerShell had written when its time limit ended it."""
    said = e.stdout or ''
    if isinstance(said, bytes):
        said = said.decode('utf-8', errors='replace')
    return [line for line in said.splitlines() if line.strip()]


def running_apps(paths):
    """Those of `paths` that a process named exactly foxglove runs from now."""
    found = ps("(Get-Process -Name foxglove -ErrorAction SilentlyContinue).Path").lower()
    return [p for p in paths if p.lower() in found]


def api_pipe():
    """Where a lab client asks: the lab app's own name while one runs (`App` sets FOXGLOVE_PIPE
    for this process and the tools it starts), else the user's own Foxglove (the cases that
    read the running app, which start none)."""
    return os.environ.get('FOXGLOVE_PIPE') or USER_PIPE


def log_lines(cfg, piece):
    """The lines of the test app's foxglove.log (in its temp config) containing `piece`."""
    log = Path(cfg) / 'logs' / 'foxglove.log'
    return [l for l in log.read_text(encoding='utf-8-sig', errors='replace').splitlines() if piece in l] if log.exists() else []


class Windows:
    """The test app's own windows, found by class among the top-level windows of its PID (the
    lab hooks of #612/#618: no mouse, no focus taken from the user's windows by these posts)."""
    WM_DISPLAYCHANGE, WM_LBUTTONUP, WM_USER_TRAYICON, SW_MINIMIZE = 0x007E, 0x0202, 6002, 6
    WM_LAB_DISPLAY_CHANGE = 0x8000 + 0x612  # overlay_restore::LAB_DISPLAY_CHANGE (WM_APP + n)
    GWL_EXSTYLE, GA_ROOT = -20, 2

    def __init__(self, pid):
        self.pid, self.u = pid, ctypes.windll.user32
        # Physical pixels, as the per-monitor-aware app reports its rects (#549 probes): an unaware
        # lab process would get scaled coordinates on a 125/150 % display. Fails harmlessly when
        # the awareness is already set.
        try:
            self.u.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
        except (AttributeError, OSError):
            pass

    def find(self, cls):
        """The pid's top-level windows of class `cls` (shown or not)."""
        from ctypes import wintypes
        found = []
        proc = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)

        def each(hwnd, _):
            pid = wintypes.DWORD()
            self.u.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
            name = ctypes.create_unicode_buffer(256)
            self.u.GetClassNameW(hwnd, name, 256)
            if pid.value == self.pid and name.value == cls:
                found.append(hwnd)
            return True
        self.u.EnumWindows(proc(each), 0)
        return found

    def rect(self, hwnd):
        from ctypes import wintypes
        r = wintypes.RECT()
        self.u.GetWindowRect(hwnd, ctypes.byref(r))
        return [r.left, r.top, r.right, r.bottom]

    def exstyle(self, hwnd):
        """The window's extended style (GWL_EXSTYLE): WS_EX_TRANSPARENT | WS_EX_LAYERED is how
        winit makes a window click-through (set_cursor_hittest(false))."""
        f = self.u.GetWindowLongPtrW
        f.restype, f.argtypes = ctypes.c_ssize_t, [ctypes.c_void_p, ctypes.c_int]
        return f(hwnd, self.GWL_EXSTYLE) & 0xFFFFFFFF

    def visible(self, hwnd):
        return bool(self.u.IsWindowVisible(hwnd))

    def enabled(self, hwnd):
        """IsWindowEnabled: WindowFromPoint skips a disabled window (as it skips a hidden one), so a
        hit test that passes the overlay by can mean a disabled overlay, not a wrong style."""
        return bool(self.u.IsWindowEnabled(ctypes.c_void_p(hwnd)))

    def region_box(self, hwnd):
        """The window region's bounding box in screen pixels (SetWindowRgn, #405), or None when
        the window has no region (the whole window hit-tests)."""
        from ctypes import wintypes
        gdi = ctypes.windll.gdi32
        rgn = gdi.CreateRectRgn(0, 0, 0, 0)
        try:
            if self.u.GetWindowRgn(hwnd, rgn) in (0, 1):  # ERROR (no region) or NULLREGION
                return None
            r = wintypes.RECT()
            gdi.GetRgnBox(rgn, ctypes.byref(r))
        finally:
            gdi.DeleteObject(rgn)
        left, top = self.rect(hwnd)[:2]
        return [r.left + left, r.top + top, r.right + left, r.bottom + top]

    def at(self, x, y):
        """The top-level window a click at (x, y) would reach: WindowFromPoint, which hit-tests as
        the mouse does (it skips WS_EX_TRANSPARENT layered windows and honours window regions)."""
        from ctypes import wintypes
        f = self.u.WindowFromPoint
        f.restype, f.argtypes = ctypes.c_void_p, [wintypes.POINT]
        hwnd = f(wintypes.POINT(int(x), int(y)))
        if not hwnd:
            return None
        g = self.u.GetAncestor
        g.restype, g.argtypes = ctypes.c_void_p, [ctypes.c_void_p, ctypes.c_uint]
        return g(hwnd, self.GA_ROOT)

    GW_HWNDPREV = 3

    def above(self, hwnd, other):
        """Whether `other` is above `hwnd` in the z-order: walked up from `hwnd` (GetWindow
        GW_HWNDPREV) over the top-level windows, bounded."""
        g = self.u.GetWindow
        g.restype, g.argtypes = ctypes.c_void_p, [ctypes.c_void_p, ctypes.c_uint]
        h = g(hwnd, self.GW_HWNDPREV)
        for _ in range(20000):
            if not h:
                return False
            if h == other:
                return True
            h = g(h, self.GW_HWNDPREV)
        return False

    def describe(self, hwnd):
        """`hwnd (class, exe, "title")`, for a report line."""
        from ctypes import wintypes
        name = ctypes.create_unicode_buffer(256)
        self.u.GetClassNameW(ctypes.c_void_p(hwnd), name, 256)
        title = ctypes.create_unicode_buffer(256)
        self.u.GetWindowTextW(ctypes.c_void_p(hwnd), title, 256)
        pid = wintypes.DWORD()
        self.u.GetWindowThreadProcessId(ctypes.c_void_p(hwnd), ctypes.byref(pid))
        exe = '?'
        k = ctypes.windll.kernel32
        k.OpenProcess.restype = ctypes.c_void_p
        h = k.OpenProcess(0x1000, False, pid.value)  # PROCESS_QUERY_LIMITED_INFORMATION
        if h:
            buf, size = ctypes.create_unicode_buffer(1024), wintypes.DWORD(1024)
            if k.QueryFullProcessImageNameW(ctypes.c_void_p(h), 0, buf, ctypes.byref(size)):
                exe = Path(buf.value).name
            k.CloseHandle(ctypes.c_void_p(h))
        return f'{hwnd} ({name.value}, {exe}, "{title.value}")'

    def foreground(self):
        f = self.u.GetForegroundWindow
        f.restype = ctypes.c_void_p
        return f()

    def others(self, overlay):
        """The pid's other shown winit windows (Settings, the editor): not the overlay."""
        return [h for h in self.find('Window Class') if h != overlay and self.visible(h)]

    def overlay(self, rect):
        """The overlay: the winit window whose rect is the one overlay.window reports."""
        return next((h for h in self.find('Window Class') if self.rect(h) == rect), None)

    def minimize(self, hwnd):
        with injecting('overlay minimize (lab hook)'):
            return self.u.ShowWindow(hwnd, self.SW_MINIMIZE)

    def display_change(self, hook=True):
        """A display change posted to the app's display watcher. With `hook`, the lab's own
        message: a lab run's app logs LAB_DISPLAY_CHANGE_LINE, settles 2.5 s and acts as for
        changed monitors. Without it, WM_DISPLAYCHANGE as Windows sends it, with the monitors as
        they are, which the app ignores (#1189)."""
        hwnds = self.find('FoxgloveOverlayDisplays')
        what, message, wparam = (('display change (lab hook)', self.WM_LAB_DISPLAY_CHANGE, 0) if hook
                                 else ('WM_DISPLAYCHANGE (lab hook)', self.WM_DISPLAYCHANGE, 32))
        with injecting(what):
            for h in hwnds:
                self.u.PostMessageW(h, message, wparam, 0)
        return bool(hwnds)

    def tray_click(self):
        """The tray icon's left-button-up, as the shell posts it to the icon's window (tray-icon
        0.24's callback message); the app reads the icon's real rect and the cursor itself."""
        hwnds = self.find('tray_icon_app')
        with injecting('tray click (lab hook)'):
            for h in hwnds:
                self.u.PostMessageW(h, self.WM_USER_TRAYICON, 0, self.WM_LBUTTONUP)
        return bool(hwnds)


WS_EX_TRANSPARENT, WS_EX_LAYERED = 0x20, 0x80000


def click_through(exstyle, visible=True):
    """A window clicks pass through (#549): hidden, or transparent and layered (winit's
    set_cursor_hittest(false))."""
    both = WS_EX_TRANSPARENT | WS_EX_LAYERED
    return not visible or exstyle & both == both


def covering(overlay, at, above):
    """#678: the window a hit test reached when it is above the overlay in the z-order (the lock
    screen, a shell notification window), else None. Such a window takes the click whatever the
    overlay's style and region are, so the hit test then says nothing about the overlay: the check
    is BLOCKED, not FAIL. A window below the overlay that still got the click is a real FAIL."""
    return at if at is not None and at != overlay and above(overlay, at) else None


def same_box(a, b, tolerance=2):
    """Two [left, top, right, bottom] boxes equal within `tolerance` pixels (the panel's region is
    its rect rounded outward, tray_panel::region)."""
    return a is not None and b is not None and all(abs(x - y) <= tolerance for x, y in zip(a, b))


# What the app logs for each lab display change it takes (overlay_restore.rs).
LAB_DISPLAY_CHANGE_LINE = 'Foxglove: lab hook: a posted display change counts as changed monitors'

# The art re-apply line (reassert::line, art_service.rs): "Foxglove: re-applied the art on <the
# art screen's name> (<trigger>)". The screen's name comes from the board profile (#695 changed
# "the right screen's art" to it), so only the stable start and the trigger are matched.
ART_REAPPLY = 'Foxglove: re-applied the art'


def is_art_reapply(line, trigger):
    """Whether `line` is the art re-apply line for `trigger` (e.g. 'display change')."""
    return ART_REAPPLY in line and line.rstrip().endswith(f'({trigger})')


def art_reapply_lines(cfg, trigger):
    """The test app's art re-apply lines for `trigger`."""
    return [l for l in log_lines(cfg, ART_REAPPLY) if is_art_reapply(l, trigger)]


# The app acts on a display change once the displays stayed as they are this long
# (display_settle::SETTLE), and for this long after that it counts the overlay becoming minimized
# as part of the change and restores it itself (overlay_restore::SETTLE).
DISPLAY_SETTLE_S = 2.5
RESTORE_SETTLE_S = 10


def api_restore_case(check, win, hwnd, cfg, window, restore, posted_at, clock=time.monotonic, sleep=time.sleep):
    """overlay.restore (`restore()`) must bring back an overlay the lab minimized, and say so with
    its own "restored to ... (api)" line. First both settles of the display change posted at
    `posted_at` (on `clock`) are waited out, with 1 s to spare: a minimize inside them is restored
    by the app, and overlay.restore then finds nothing to do (#1542). `window()` reads
    overlay.window. BLOCKED when a display change restored the overlay all the same (Windows sent
    one of its own, #678)."""
    left = posted_at + DISPLAY_SETTLE_S + RESTORE_SETTLE_S + 1 - clock()
    if left > 0:
        sleep(left)  # bounded: one wait, at most the two settles
    own = len(log_lines(cfg, '(display change)'))
    before = len(log_lines(cfg, '(api)'))
    win.minimize(hwnd)
    minimized, _ = wait(window, lambda o: o and o['iconic'], 5)
    o = restore()
    # The app answers overlay.restore after its check logged, so the line is there by now.
    lines = [l for l in log_lines(cfg, '(api)')[before:] if 'restored to' in l]
    other = [l for l in log_lines(cfg, '(display change)')[own:] if 'restored to' in l]
    if other and not lines:
        why = f'a display change restored the overlay before overlay.restore, as designed: {other[-1]}'
        check('overlay.restore: back on screen', False, why, blocked=True)
        check('overlay.restore: its log line', False, why, blocked=True)
        return
    check('overlay.restore: back on screen', bool(lines and o and o['on_screen'] and not o['iconic']),
          {'minimized first': minimized, 'overlay': o})
    check('overlay.restore: its log line', bool(lines), lines[-1:] or log_lines(cfg, '(api)')[before:][-1:])


def centre(box):
    return ((box[0] + box[2]) // 2, (box[1] + box[3]) // 2)


def outside(box, rect, margin=40):
    """A point inside `rect` (the overlay) but at least `margin` px outside `box` (the panel), or
    None: the corner of the overlay farthest from the panel."""
    corners = [(rect[0] + margin, rect[1] + margin), (rect[2] - margin, rect[1] + margin),
               (rect[0] + margin, rect[3] - margin), (rect[2] - margin, rect[3] - margin)]

    def gap(p):
        dx = max(box[0] - p[0], 0, p[0] - box[2])
        dy = max(box[1] - p[1], 0, p[1] - box[3])
        return max(dx, dy)
    best = max(corners, key=gap)
    return best if gap(best) >= margin else None


def kill(name):
    try:
        ps(f'Get-Process {name} -ErrorAction SilentlyContinue | Stop-Process -Force')
    except subprocess.TimeoutExpired:  # said, not raised: the run still gives the user's app back
        say_if_possible(f'{name} may still be running: stopping it took over {PS_TIMEOUT_S} s; end it in Task Manager')


class Checks:
    def __init__(self):
        self.results = []

    def __call__(self, name, ok, detail, blocked=False):
        status = 'BLOCKED' if blocked else 'PASS' if ok else 'FAIL'
        self.results.append(status)
        print(f'{status} {name}: {detail}', flush=True)
        return ok

    def finish(self):
        """Prints the result; exit code 0 PASS, 1 FAIL, 2 BLOCKED (nothing failed, something blocked)."""
        r = 'FAIL' if 'FAIL' in self.results or not self.results else 'BLOCKED' if 'BLOCKED' in self.results else 'PASS'
        print('RESULT', r, flush=True)
        sys.exit({'PASS': 0, 'FAIL': 1, 'BLOCKED': 2}[r])


def start_guard(app_pid, previous):
    """Starts restore_guard.py, detached, for the test app `app_pid` and the user's `previous`
    paths. A run killed before it gave the user's app back (a timeout, an abort) leaves that to the
    guard: once this process is gone it stops the test app, starts the user's again, and says which
    lights the run had changed and not put back (lights_changing)."""
    guard = Path(__file__).with_name('restore_guard.py')
    return subprocess.Popen([sys.executable, '-I', str(guard), str(os.getpid()), str(app_pid), *previous],
                            creationflags=0x00000008 | 0x00000200,  # detached, its own group
                            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


class App:
    """Runs the build under test with `env`. The build is a lab build, unless the case says
    `release`: then it must be a new release build, which gives an outside tool only what the user
    allowed (#1449).

    A case that asks for something of the real PC (`real_keyboard=True`, ...) takes the real desktop
    (realdesk) and stops the user's Foxglove for the duration. One that asks for nothing runs beside
    the user's Foxglove and other lab apps: its own settings folder, local API name and feed port."""

    release = False
    desk = True           # whether the case asked for something of the real PC
    hold = lane = None    # its share of the real desktop; or what unmarks a lab app that has none

    def __init__(self, exe, cfg, env=None, plugins=(), real_mic=False, real_keyboard=False, real_lights=False,
                 real_windows=False, real_tray=False, release=False):
        self.exe, self.cfg, self.plugins = tool(exe, '--app'), cfg, plugins
        self.release = release
        self.desk = bool(real_mic or real_keyboard or real_lights or real_windows or real_tray)
        # The lab's launch marker (FOXGLOVE_APP_OK=1) rides with the temp settings folder: together they
        # are a lab run to the app, and a lab build's pipe then gives the harness the free permissions
        # and LAB_PERMISSIONS without a dialog (docs/local-api.md, #1449). __enter__ refuses to start
        # anything unless On-call set the marker and the app is a lab build.
        # The environment is built, not copied (lab_env, #1528): an opt-in switch (the microphone
        # #1526, the keyboard, the PC's lights, windows, the tray icon) reaches the test app only
        # from a case that asked for it and only when On-call set it, whatever the shell or the
        # case's own `env` says; other widening switches never come from the shell; and the app
        # serves this run's own local API name.
        self.env = lab_env.child_env(os.environ, cfg, PIPE, env, real_mic=real_mic,
                                     real_keyboard=real_keyboard, real_lights=real_lights,
                                     real_windows=real_windows, real_tray=real_tray)

    def __enter__(self):
        require_app_ok()  # every app-level case launches Foxglove: On-call's OK only
        # One App at a time: a second one would stop the first lab app, start it again later as if
        # it were the user's, and share this run's API name with it.
        if os.environ.get('FOXGLOVE_PIPE') == PIPE:
            raise RuntimeError('a lab app of this run is still up: leave it before starting another')
        # Which build it is, before the user's app is stopped.
        (require_release_build if self.release else require_lab_build)(self.exe)
        if not self.desk:
            self.previous = []  # nothing of the user's is stopped, so there is nothing to give back
            self._launch()
            return self
        self.hold = realdesk.acquire('a lab app on the real desktop')
        try:
            self._clear_the_desk()
            self._launch()
        except BaseException:
            self._leave_the_desk()
            raise
        return self

    def _clear_the_desk(self):
        """Stops the user's Foxglove, and the add-ons the case names, keeping what to start again."""
        # Exactly the app's process name: test binaries such as foxglove_plugin_host-*.exe are other
        # sessions' work and must never be stopped.
        # Then a wait on those processes' own exit (an event, at most 20 s) in place of a fixed 2 s:
        # the test app must not start while the user's still holds the keyboard's HID handles.
        # A lab build left running (#1449) is stopped with the rest and not kept for later. A lab app
        # that uses nothing of the real PC (realdesk.mark_lane) is another lane's: it stays.
        try:
            stopped = ps(f"$p = @(Get-Process -Name foxglove -ErrorAction SilentlyContinue | {realdesk.NOT_A_LANE}); "
                         "$p | % { $_.Path }; $p | Stop-Process -Confirm:$false; "
                         "$p | Wait-Process -Timeout 20 -ErrorAction SilentlyContinue")
        except subprocess.TimeoutExpired as e:
            give_back(said_before_timeout(e))  # the paths are written before anything is stopped
            say_if_possible("stopping the user's Foxglove timed out: check that it runs, then run again")
            raise
        # One path a line: a path may have spaces in it.
        self.previous = without_lab_builds([p for p in stopped.splitlines() if p.strip()])
        for p in self.plugins:
            kill(p)

    def _leave_the_desk(self):
        hold, self.hold = self.hold, None
        if hold:
            hold.release()

    def _launch(self):
        """Starts the test app and its restore guard."""
        # From here this process and the tools it starts (the lab tool, the command-line client)
        # ask the lab app, on its own name; restore() gives the name up again.
        os.environ['FOXGLOVE_PIPE'] = PIPE
        try:
            self.proc = subprocess.Popen([str(self.exe)], env=self.env, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        except OSError:
            self.restore()  # no test app: the user's comes straight back
            raise
        if not self.desk:
            self.lane = realdesk.mark_lane(self.proc.pid)
        self.stopped = False
        self.guard = start_guard(self.proc.pid, self.previous)

    def restart(self):
        """Stops the test app and starts a fresh one on the same config folder and env (restart
        parity, #1053); the user's Foxglove stays stopped in between. The old guard is stopped by
        its own handle first: one guard per test app, so an abort restores the user's app once."""
        self.stop()
        self.guard.terminate()
        self.guard.wait(10)
        self._launch()

    def exited(self):
        """The test app's exit code once it has ended, else None."""
        return self.proc.poll()

    def exit_report(self):
        """Why the test app is gone, from its exit code and its log (in the temp config). Waits
        up to 10 s for a closing app to end (its pipe can break a moment before it exits)."""
        try:
            self.proc.wait(10)
        except subprocess.TimeoutExpired:
            pass
        return exit_report(self.proc.poll(), log_lines(self.cfg, 'Foxglove'))

    def __exit__(self, *exc):
        try:
            self.stop()
        finally:
            self.restore()

    def stop(self):
        """Stops the test app (by its own process handle); its plugins too. Idempotent."""
        if self.proc.poll() is not None and not getattr(self, 'stopped', False):
            # A console that can't be written must not keep the app and its plugins from being stopped.
            try:
                why = self.exit_report()
            except OSError as e:  # an unreadable log must not end the stop either
                why = f'no exit report ({e})'
            say_if_possible(f'the test app had already ended: {why}')
        self.stopped = True
        self.proc.terminate()
        try:
            self.proc.wait(10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        time.sleep(1)
        lane, self.lane = self.lane, None
        if lane:
            lane()
        # A hard-stopped app can leave its plugin until the plugin notices. By name only where this
        # run has the desk: beside the user's Foxglove that name may be the user's add-on.
        for p in self.plugins if self.desk else ():
            kill(p)

    def restore(self):
        """Starts the user's Foxglove again by its path(s), as it was before; once only. A lab
        build is left stopped (`give_back`). Returns the paths running again."""
        previous, self.previous = self.previous, []
        if os.environ.get('FOXGLOVE_PIPE') == PIPE:
            del os.environ['FOXGLOVE_PIPE']  # the lab app is gone: clients ask the user's again
        try:
            previous = give_back(previous)
            if not previous:
                return []
            time.sleep(5)
            alive = running_apps(previous)
            print('restored:', alive if alive == previous else f'{alive} of {previous} (check!)', flush=True)
            return alive
        finally:
            self._leave_the_desk()  # last: the next run finds the user's app running again


def feed_messages(port, token, seconds, alive=None):
    """Yields the live feed's JSON text messages for at most `seconds` (a minimal websocket client:
    handshake, then frames). The feed pushes each message: reading waits on the socket, no polling.
    A refused connect (the feed not listening yet, just after a start) is tried again every 0.5 s
    while `alive()` holds (the test app runs), within the same `seconds`: bounded and gated."""
    import base64, socket, struct
    end = time.time() + seconds
    while True:
        try:
            s = socket.create_connection(('127.0.0.1', port), timeout=5)
            break
        except OSError:
            if time.time() > end or (alive is not None and not alive()):
                return
            time.sleep(0.5)
    key = base64.b64encode(os.urandom(16)).decode()
    s.sendall((f'GET /live?token={token} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n'
               f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n').encode())
    buf = b''
    while b'\r\n\r\n' not in buf:
        chunk = s.recv(4096)
        if not chunk:
            return
        buf += chunk
    buf = bytearray(buf.split(b'\r\n\r\n', 1)[1])
    s.settimeout(1)

    def fill(want):
        # In place, so a timeout mid-frame keeps what came. The feed closed the connection (recv
        # gives b''): the generator ends, it never spins.
        while len(buf) < want:
            chunk = s.recv(65536)
            if not chunk:
                raise ConnectionError('the feed closed the connection')
            buf.extend(chunk)
    try:
        while time.time() < end:
            try:
                fill(2)
                n = buf[1] & 0x7f
                at = 2
                if n == 126:
                    fill(4)
                    n, at = struct.unpack('>H', buf[2:4])[0], 4
                elif n == 127:
                    fill(10)
                    n, at = struct.unpack('>Q', buf[2:10])[0], 10
                fill(at + n)
            except socket.timeout:
                continue
            except OSError:
                return
            payload = bytes(buf[at:at + n])
            del buf[:at + n]
            if not payload:
                continue
            try:
                yield json.loads(payload)
            except ValueError:
                continue
    finally:
        s.close()


def art_put_back(start, store_text):
    """The `art.select` target that puts the right half back on what it showed before a case
    (`start`: art.status then), and its words; (None, why) when it can't be (#1075: a case left
    the user's right half on ink-fixture). A built-in by name, a kept place by number, a pushed
    set from the `[art_pushed]` record in `store_text` (the user's own store, read only), while
    its file is still there. A case calls it before it changes anything and stops if it's None."""
    import tomllib
    if not start:
        return None, 'no art status from the keyboard before the case'
    if start.get('built_in'):
        return {'built_in': start['built_in']}, f"the built-in {start['built_in']}"
    if start.get('slot') is not None:
        return {'slot': start['slot']}, f"kept place {start['slot']}"
    if not start.get('pushed'):
        return None, f"a piece Foxglove can't name ({start.get('name')})"
    try:
        record = tomllib.loads(store_text or '').get('art_pushed') or {}
    except tomllib.TOMLDecodeError:
        record = {}
    path = record.get('path')
    if not path:
        return None, "a pushed set the user's Foxglove has no record of"
    if not Path(path).is_file():
        return None, f'a pushed set whose recorded file is gone ({path})'
    return {'file': path}, f'the pushed set again, from {path}'


def right_way_back(words):
    """What a person does when the right half may still show what a lab run put there; `words` are
    art_put_back's for what it showed before the run."""
    words = words.replace('the pushed set again, from', 'a pushed set from')
    return ('Right half picture (a lab run changes it): pick it again in Foxglove (tray Next, or the art '
            f'picker); before the run it showed {words}.')


def right_half_before(check, start):
    """Call before a case changes the right half's picture (`start`: art.status then). Notes the way
    back for restore_guard.py and returns what put_right_half_back needs. When the picture couldn't
    be put back afterwards, the check is BLOCKED and None comes back: change nothing then."""
    try:
        store = REAL_STORE.read_text(encoding='utf-8', errors='replace')
    except OSError:
        store = ''
    back, words = art_put_back(start, store)
    if back is None:
        check('the right half can be put back afterwards', False,
              f'it shows {words}; put it on a built-in (tray Next, or the art picker) and run again', blocked=True)
        return None
    print('afterwards the right goes back to', words, flush=True)
    way_back = right_way_back(words)
    lights_changing(way_back)
    return back, words, way_back


def put_right_half_back(check, select, kept):
    """A case's last step on the picture (its `finally`): `select(target)` makes the art.select call
    that puts back what right_half_before kept. The note goes only once that call succeeds; a failed
    one is a FAIL check naming the way back."""
    back, words, way_back = kept
    try:
        print('back to', words, select(back), flush=True)
    except (OSError, RuntimeError, ValueError) as e:
        return check('the right half put back', False, f'{e}. {way_back}')
    lights_put_back(way_back)
    return check('the right half put back', True, words)


def feed_art_facts(messages, until):
    """Folds the feed's messages into its art facts, {'state_art': state.art (the name),
    'art': {'from', 'name', 'frames', 'missing'} or None}, after each message; returns the first
    facts `until(facts)` accepts, else the last ones (None when no message came)."""
    facts = None
    for m in messages:
        t = m.get('t')
        if t in ('hello', 'state'):
            # The hello nests the state; a `state` message is the state itself, flat (#1075:
            # reading `m['state']` there made every state after the hello `state_art: None`).
            state = (m.get('state') or {}) if t == 'hello' else m
            facts = {'art': None, **(facts or {}), 'state_art': state.get('art')}
        elif t == 'art':
            a = m.get('art')
            facts = {'state_art': None, **(facts or {}),
                     'art': a and {'from': a.get('from'), 'name': a.get('name'), 'frames': bool(a.get('nva')),
                                   'missing': a.get('missing')}}
        else:
            continue
        if until(facts):
            return facts
    return facts


def wait_fact(name, key, pred, seconds):
    """Waits for fact `key` to satisfy `pred` (its value, None while unset): its value now, then its
    `facts.changed` events, on an API connection of its own (a read that never ends holds only that
    one). Bounded by `seconds`. Returns the value `pred` accepted, else None. No polling."""
    import threading
    api = connect(name, [f'facts.read:{key}'], seconds)
    got = []

    def follow():
        try:
            api.call('facts.subscribe', {'pattern': key})
            now = api.call('facts.get', {'key': key}).get('value')
            if pred(now):
                got.append(now)
                return
            buf = b''
            while True:
                c = api.pipe.read(1)
                if not c:
                    return
                buf += c
                if c == b'\n':
                    msg, buf = json.loads(buf), b''
                    p = msg.get('params') or {}
                    if msg.get('method') == 'facts.changed' and p.get('key') == key and pred(p.get('value')):
                        got.append(p.get('value'))
                        return
        except (OSError, RuntimeError, ValueError):
            return

    t = threading.Thread(target=follow, daemon=True)
    t.start()
    t.join(seconds)
    if not t.is_alive():
        api.close()
    return got[0] if got else None


def restart_parity(app, check, name, establish, read):
    """One restart-parity case (#1053, docs/agents.md "Restart parity"): a fact a feature
    publishes must come back the same after Foxglove restarts while the keyboard keeps going.

    `establish()` makes the state through the app's real interfaces (the local API, the UI flow),
    never by writing the store by hand; `read(want)` reads the published facts and returns as soon
    as they equal `want` (`want` None: as soon as the state is there), else what it last saw at its
    bound (None for nothing). The test app is then stopped and started fresh on the same config
    folder (`App.restart`), and the facts must be the same. Returns (before, after)."""
    establish()
    before = read(None)
    if not check(f'{name}: published before the restart', before is not None, before):
        return before, None
    app.restart()
    after = read(before)
    check(f'{name}: the same after a restart', after == before, f'before {before}; after {after}')
    return before, after


# Windows' NTSTATUS codes a crashed process exits with, as unsigned 32-bit.
CRASH_CODES = {0xC0000005: 'an access violation', 0xC0000409: 'a stack buffer overrun (abort)',
               0xC00000FD: 'a stack overflow', 0xC0000374: 'heap corruption'}


def exit_report(code, lines):
    """One line on how the test app ended: its exit code read as a crash, a Rust panic or a quit,
    and the last lines of its log. A panic's own log line ("Foxglove: panic in …") wins."""
    if code is None:
        return 'still running'
    tail = [l for l in lines if 'Foxglove' in l][-3:]
    panic = [l for l in lines if 'Foxglove: panic in ' in l]
    quits = [l for l in lines if 'the overlay window closed; quitting' in l or 'Quit from the tray menu' in l]
    c = code & 0xFFFFFFFF
    if panic:
        why = f'a panic: {panic[-1]}'
    elif c in CRASH_CODES:
        why = f'a crash ({CRASH_CODES[c]}, 0x{c:08X})'
    elif c == 101:
        why = 'a Rust panic (exit code 101)'
    elif c == 0 and quits:
        why = f'it quit on its own (exit code 0), not a crash: {quits[-1]}'
    elif c == 0:
        why = ('it quit on its own (exit code 0), not a crash; builds before #618\'s fix log no line '
               'for a window-loop exit')
    elif c == 1:
        why = 'it was stopped, or failed to start (exit code 1)'
    else:
        why = f'exit code {code} (killed or crashed)'
    return f'{why}; its log ends: {tail}'


def rgb(lab, env):
    """Both halves' underglow as RGB_STATE reports it: [{on, hue, sat, brt, effect}] * 2."""
    out = subprocess.run([str(tool(lab)), '--allow-app', 'status'], capture_output=True, text=True, encoding='utf-8',
                         errors='replace', env=env, cwd=REPO, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout
    line = next((l for l in out.splitlines() if l.startswith('RGB_STATE')), '')
    return [dict(on=h[0] == 'true', hue=int(h[1]), sat=int(h[2]), brt=int(h[3]), effect=int(h[4]))
            for h in re.findall(r'on: (\w+), hue: (\d+), sat: (\d+), brightness: (\d+), effect: (\d+)', line)]


def colour_effects(lab, env):
    """The underglow effects the keyboard says it draws in the chosen colour (RGB_STATE byte 29,
    #626), one bit per effect number; 0 for firmware that says none; None when `foxglove-lab
    status` didn't answer with it."""
    out = subprocess.run([str(tool(lab)), '--allow-app', 'status'], capture_output=True, text=True, encoding='utf-8',
                         errors='replace', env=env, cwd=REPO, timeout=60, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout
    line = next((l for l in out.splitlines() if l.startswith('RGB_STATE')), '')
    m = re.search(r'colour_effects: (?:None|Some\((\d+)\))', line)
    return None if not m else int(m[1] or 0)


def underglow_boards(devices):
    """The ids, in a devices.list answer, of the devices whose lights are the underglow rgb() reads: a
    keyboard on Foxglove's own link, which alone has lighting and settings together."""
    return [d['id'] for d in devices if {'lighting', 'settings'} <= set(d['caps'])]


def same(a, b):
    """Whether two rgb() readings agree on each half's on/off, colour, effect and brightness. The
    brightness is the stored one: dimming on battery doesn't change it."""
    key = lambda s: [(h['on'], h['hue'], h['sat'], h['brt'], h['effect']) for h in s]
    return len(a) == len(b) == 2 and key(a) == key(b)


def hue_is(hue, tolerance=5):
    return lambda s: len(s) == 2 and all(h['on'] and min(abs(h['hue'] - hue), 360 - abs(h['hue'] - hue)) <= tolerance for h in s)


def wait(read, pred, seconds, poll=0.5):
    """Polls `read()` until `pred` holds or `seconds` pass; returns (ok, last value)."""
    end = time.time() + seconds
    while True:
        v = read()
        if pred(v):
            return True, v
        if time.time() > end:
            return False, v
        time.sleep(poll)


def colour_taken(read, original, hue, seconds, tolerance=5):
    """Waits for a plugin's colour on both halves and says whether the reading proves a lease:
    (proven, unprovable, last reading). A half that read as that colour before the run and reads
    exactly the same now proves nothing."""
    shows = hue_is(hue, tolerance)

    def unmoved(s):
        return any(now == was and shows([was, was]) for now, was in zip(s, original))

    ok, s = wait(read, lambda s: len(original) == 2 and shows(s) and not unmoved(s), seconds)
    return ok, not ok and shows(s), s


def leased_colour(check, name, read, original, hue, seconds, tolerance=5):
    """colour_taken as a check; True only when the colour was proven."""
    ok, unprovable, s = colour_taken(read, original, hue, seconds, tolerance)
    if unprovable:
        check(name, False, f'the underglow already read as hue {hue} before this and has not changed, so this '
              'would pass with no lease: fix any earlier line or set another colour on the Lights page, and run '
              f'again ({s})', blocked=True)
    else:
        check(name, ok, s)
    return ok


def given_back(check, name, taken, read, original, seconds, due=True):
    """The underglow reads as before the run again. Lights that still differ fail. Reading as before
    says something only after the colour was seen to be `taken`: lights that never changed read so
    too. `due`: the step that gives them back was seen to happen; without it a lease may rightly
    still hold them, so nothing is read."""
    if not due:
        check(name, False, 'the step that gives the lights back was not seen to happen, so how they read now proves '
              'nothing: fix the earlier line and run again', blocked=True)
        return False
    ok, s = wait(read, lambda s: same(s, original), seconds)
    if len(original) != 2 or (not taken and len(s) != 2):
        check(name, False, f'no reading of both halves to compare (before {original}, now {s}): check that the '
              'keyboard answers and run again', blocked=True)
    elif ok and not taken:
        check(name, False, 'the lights were not seen to change, so reading as before proves nothing: fix the earlier '
              f'line or set another colour on the Lights page, and run again ({s})', blocked=True)
    else:
        check(name, ok, s)
        return ok
    return False


class AppGone(RuntimeError):
    """The app's end of the API pipe is gone: the app ended (see App.exit_report)."""


class ApiMismatch(RuntimeError):
    """The running app doesn't speak the API version this client asks for (error code 7): a lab and
    an app from different trees (#669's gate). BLOCKED, not FAIL."""


# The local API's "version not served" error (crates/plugin-api/src/rpc.rs code::VERSION).
API_VERSION_ERROR = 7


class Api:
    """A client of Foxglove's local API over its named pipe (docs/local-api.md), as an outside tool."""

    def __init__(self, name, permissions, api='1.2'):
        self.pipe = open(api_pipe(), 'r+b', buffering=0)
        self.next = 0
        try:
            self.granted = self.call('initialize', {'api': api, 'client': {'name': name, 'version': '1'},
                                                    'permissions': permissions})['granted']
        except RuntimeError as e:
            if getattr(e, 'code', None) == API_VERSION_ERROR:
                self.pipe.close()
                raise ApiMismatch(f'{e.message} (this lab client asks for API {api}): run the app built '
                                  'from this tree') from e
            raise

    def call(self, method, params):
        """The call's result; raises RuntimeError with the API error, and AppGone when the pipe
        broke (the app ended: on Windows a write to a closed pipe is OSError 22, EINVAL)."""
        self.next += 1
        try:
            self.pipe.write((json.dumps({'jsonrpc': '2.0', 'id': self.next, 'method': method, 'params': params}) + '\n').encode())
        except OSError as e:
            raise AppGone(f'{method}: the API pipe is closed ({e})') from e
        buf = b''
        while True:
            try:
                c = self.pipe.read(1)
            except OSError as e:
                raise AppGone(f'{method}: the API pipe is closed ({e})') from e
            if not c:
                raise AppGone(f'{method}: Foxglove closed the connection')
            buf += c
            if c == b'\n':
                msg, buf = json.loads(buf), b''
                if msg.get('id') == self.next:
                    if 'error' in msg:
                        e = RuntimeError(f"{method}: {msg['error']}")
                        e.code = msg['error'].get('code') if isinstance(msg['error'], dict) else None
                        e.message = msg['error'].get('message', '') if isinstance(msg['error'], dict) else str(msg['error'])
                        raise e
                    return msg['result']

    def close(self):
        self.pipe.close()


def connect(name, permissions, seconds=30, api='1.2', may_refuse=()):
    """Waits for the app's pipe (it comes up a few seconds after start). An app that doesn't speak
    the client's API (`api`: the oldest version with the calls the script makes) ends the script
    BLOCKED (exit 2), naming both versions. So does one that doesn't give every permission asked
    for (LAB_REFUSED and `may_refuse` aside, which the case judges itself), naming those: the case
    could not check what it is there to check."""
    end = time.time() + seconds
    while True:
        try:
            client = Api(name, permissions, api)
            break
        except ApiMismatch as e:
            print(f'BLOCKED {name}: {e}', flush=True)
            print('RESULT BLOCKED', flush=True)
            raise SystemExit(2)
        except OSError:
            if time.time() > end:
                raise
            time.sleep(0.5)
    missing = [p for p in permissions if p not in client.granted and p not in LAB_REFUSED and p not in may_refuse]
    if missing:
        client.close()
        print(f'BLOCKED {name}: Foxglove did not give {", ".join(missing)}. Run the case with a lab build '
              f'of this tree ({LAB_BUILD_COMMAND}); a permission the lab build still does not give goes into '
              'LAB_PERMISSIONS (scripts/lab/labkit.py and app/src/foxglove/pipe_run.rs)', flush=True)
        print('RESULT BLOCKED', flush=True)
        raise SystemExit(2)
    return client


# The app's answer when a lighting write came before the keymap was read (#655, api.rs
# LIGHTING_NOT_KNOWN): it already waited 5 s for it. "not supported" means the keymap has none.
LIGHTING_NOT_KNOWN = "the keyboard's lighting isn't known yet (keymap not read)"


def set_lights(api, params):
    """`lighting.set` with one more try when a freshly started app hasn't read the keymap yet
    (#655): the app's own wait is bounded (5 s), so is this (one retry). Any other error raises."""
    try:
        return api.call('lighting.set', params)
    except AppGone:
        raise
    except RuntimeError as e:
        if LIGHTING_NOT_KNOWN not in str(e):
            raise
        print(f'restore_lights: {e}; trying once more', flush=True)
    return api.call('lighting.set', params)


def lights_note(pid=None):
    """Where a run (this one, or the one with process id `pid`) keeps the way back for each light it
    has changed and not yet put back, one a line. restore_guard.py reads it when the run ends."""
    return Path(tempfile.gettempdir()) / f'foxglove-lab-lights-{pid or os.getpid()}.txt'


def _write_note(change):
    """Rewrites this run's note with `change(its lines)`; no lines, no file. A note that can't be
    written is said, and never stops a case or a restore."""
    note = lights_note()
    try:
        try:
            lines = note.read_text(encoding='utf-8').splitlines()
        except FileNotFoundError:
            lines = []
        lines = change(lines)
        if lines:
            note.write_text(''.join(f'{x}\n' for x in lines), encoding='utf-8')
        else:
            note.unlink(missing_ok=True)
    except OSError as e:
        print(f'lights: {note} could not be updated ({e})', flush=True)


def lights_changing(way_back, said='lights: if this run is cut short, nothing puts them back.'):
    """Call before a case changes a light (or, with its own `said`, anything else it must put back):
    keeps `way_back` until lights_put_back, and says now, while someone is reading, what to do if the
    run is cut short."""
    _write_note(lambda lines: lines if way_back in lines else lines + [way_back])
    print(f'{said} {way_back}', flush=True)


def lights_put_back(way_back):
    """What `way_back` is about is as it was before the run."""
    _write_note(lambda lines: [x for x in lines if x != way_back])


MICROPHONE_SAID = 'microphone: if this run is cut short, nothing puts it back.'


def microphone_way_back(original, audio_script):
    """What a person does when a case could not put the microphone back to `original` (what
    `audio_script get` read): one line with each default microphone's earlier mute and volume. Only
    the words: the cases that drive the microphone run the script, and name it here."""
    back = ('Microphone mute and volume (a lab run changes them): set them back in Windows Settings > System > '
            'Sound, under Input.')
    read = [e for e in original if e.get('id') and 'muted' in e and 'volume' in e]
    if not read:
        return f'{back} There is no earlier reading, so check them and set them as you want them.'
    words, commands = [], []
    for e in read:
        name = ' '.join(str(e.get('name') or 'unnamed').split())  # the device's own words, kept to one line
        words.append(f"default {e['role']} microphone \"{name}\": {'muted' if e['muted'] else 'not muted'}, "
                     f"volume {round(e['volume'] * 100)}%")
        commands.append(f'powershell -NoProfile -ExecutionPolicy Bypass -File "{audio_script}" set '
                        f"{e['role']} {1 if e['muted'] else 0} {e['volume']}")
    return (f"{back} Before the run, {'; '.join(words)}. Or, while those are still the default microphones, run in "
            f"PowerShell: {' ; '.join(commands)}")


UNDERGLOW_EFFECTS = ['Solid', 'Breathe', 'Spectrum', 'Swirl']  # ZMK's underglow effects, by number


def underglow_way_back(original):
    """What a person does when a case could not put the underglow back to `original` (an rgb()
    reading): one line, naming each thing to set and each half's earlier value."""
    back = "Underglow (on or off, colour, effect, brightness): set it back on Foxglove's Lights page."
    if len(original) != 2:
        return f'{back} There is no earlier reading, so look at the keyboard and set it as you want it.'

    def words(h):
        number = h['effect']
        effect = UNDERGLOW_EFFECTS[number] if 0 <= number < len(UNDERGLOW_EFFECTS) else f'number {number}'
        return (f"{'on' if h['on'] else 'off'}, colour hue {h['hue']} saturation {h['sat']}, effect {effect}, "
                f"brightness {h['brt']}")

    left, right = map(words, original)
    if left == right:
        return f'{back} Before the run, both halves: {left}.'
    return (f'{back} Before the run, left half: {left}; right half: {right}. The PC writes both halves at once, '
            "so the right half's own earlier values cannot be set from here.")


def restore_lights(exe, lab, original):
    """Puts the underglow back to `original` (an rgb() reading) through a short run of the app with no
    plugins: a hard-stopped app can't give back a plugin's lease, so the lights would stay leased.
    The case's own App must be left first. True when the keyboard then reads as `original`; otherwise
    one line says it isn't, and the way back (a refused write or an app that did not start included)."""
    way_back = underglow_way_back(original)
    if len(original) != 2:
        print(f'lights NOT restored: no reading from before the run. {way_back}', flush=True)
        return False
    try:
        ok, s = _set_underglow(exe, lab, original)
    except (Exception, SystemExit) as e:  # an interrupt passes: the note stays for the guard
        print(f'lights NOT restored: {e!r}. {way_back}', flush=True)
        return False
    if ok:
        lights_put_back(way_back)
    print('lights restored' if ok else f'lights NOT restored: {s} (wanted {original}). {way_back}', flush=True)
    return bool(ok)


def put_lights_back(check, exe, lab, original):
    """A case's last step on the underglow (its `finally`): restore_lights, reported as a check."""
    ok = restore_lights(exe, lab, original)
    return check('the underglow is as before the run', ok, original if ok else underglow_way_back(original))


def require_underglow_reading(check, original):
    """Without a reading to put back, a case is BLOCKED before it changes anything."""
    if len(original) != 2:
        check('the underglow is read before the run changes it', False, f'RGB_STATE {original}', blocked=True)
        check.finish()


@contextmanager
def underglow_kept(check, exe, lab, original):
    """Around a case's App: `with underglow_kept(...) as changing, App(...) as app:`. The case calls
    changing() before its first change. Once the App is left, however it is left, the underglow is
    put back and that is a check. A case that stopped before changing() writes nothing."""
    require_underglow_reading(check, original)
    changed = []

    def changing():
        changed.append(True)
        lights_changing(underglow_way_back(original))

    try:
        yield changing
    finally:
        if changed:
            put_lights_back(check, exe, lab, original)


def _set_underglow(exe, lab, original):
    cfg = temp_config('foxglove-restore-')
    with App(exe, cfg, real_keyboard=True) as app:  # it sets the real keyboard's lights back (#1528)
        api = connect('test-lab-restore', ['devices.read', 'lighting.write'])
        h = original[0]
        for device in underglow_boards(api.call('devices.list', {})['devices']):
            set_lights(api, {'device': device, 'on': h['on'], 'effect': str(h['effect']),
                             'color': {'hue': h['hue'], 'saturation': h['sat'], 'brightness': h['brt']}})
        ok, s = wait(lambda: rgb(lab, app.env), lambda s: same(s, original), 10)
        api.close()
    return ok, s


if __name__ == '__main__':
    # The "user is working" gate On-call runs before a soak or a typing step, with the harness's
    # own input left out:  python scripts/lab/labkit.py idle [--min 120]   (exit 0, or 2 BLOCKED)
    import argparse
    ap = argparse.ArgumentParser(description='labkit tools')
    ap.add_argument('what', choices=['idle'])
    ap.add_argument('--min', type=float, default=120, help='seconds of user idle needed')
    require_user_idle(ap.parse_args().min)
