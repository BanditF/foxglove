r"""Which lab lane a run is in (docs/hideout-lab.md "Three lanes").

The real desktop is one: its input, pixels, focus and tray, and the real keyboard, sound and
lights. A lab step that uses any of it holds the named mutex `Local\Foxglove.Lab.RealDesk` while it
does (`real_desktop`, or `acquire` and `release`); `foxglove-lab` takes the same one
(crates/foxglove-lab/src/desk.rs). A step that finds it held waits on it (Windows wakes it; nothing
polls), at most WAIT_S, then ends BLOCKED. A holder that was killed leaves the mutex abandoned: the
next one gets it. A run that had to wait asks scripts/ops/game-check.ps1 again before it goes on: a
game may have started meanwhile.

A tool the holder starts (the lab tool, another script) works inside the holder's turn and never
waits for its own parent: every lab script adds its process id to FOXGLOVE_LAB_REALDESK_HELD, which
its children inherit, and while it holds the desk it keeps the named event
`<mutex>.Holder.<its pid>`. A process that finds the desk held, with such an event for one of the
ids it inherited, is that holder's child.

A lab app that uses nothing of the real PC takes no lock. It is marked while it runs
(`mark_lane`), so a run that clears the desk leaves it alone (NOT_A_LANE). Off Windows (the Linux
CI runner) all of this does nothing. A test process (unittest) locks a name of its own, so a gate
that runs beside a lab run neither waits for it nor holds it up.
"""
import ctypes
import os
import subprocess
import sys
import threading
from contextlib import contextmanager
from pathlib import Path

NAME = r'Local\Foxglove.Lab.RealDesk'
HELD = 'FOXGLOVE_LAB_REALDESK_HELD'
LANE = 'Local\\Foxglove.Lab.Lane.'
WAIT_S = 30 * 60  # the fallback; the mutex's release is the event
GAME_CHECK = Path(__file__).resolve().parents[1] / 'ops' / 'game-check.ps1'
# A PowerShell pipeline filter over processes: those that are not a marked lab app.
NOT_A_LANE = ("Where-Object { $h = $null; -not [Threading.EventWaitHandle]::TryOpenExisting("
              f"('{LANE}' + $_.Id), [ref]$h) }}")
OBJECT_0, ABANDONED, TIMEOUT, SYNCHRONIZE = 0, 0x80, 0x102, 0x00100000

_lock = threading.Lock()
_held = {}  # mutex name -> [how many blocks of this process hold it, its _Owner]


def chain():
    """The process ids of the lab scripts above this process, and its own."""
    return [p for p in os.environ.get(HELD, '').split(',') if p.isdigit()]


def _join_chain():
    """Adds this process to FOXGLOVE_LAB_REALDESK_HELD, at import: before anything copies the
    environment for a child."""
    me = str(os.getpid())
    os.environ[HELD] = ','.join([p for p in chain() if p != me][-7:] + [me])


_join_chain()


def lock_name():
    """The mutex this process locks."""
    return f'{NAME}.test{os.getpid()}' if 'unittest' in sys.modules else NAME


def _kernel():
    k = ctypes.WinDLL('kernel32', use_last_error=True)
    h, d, b, s = ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_wchar_p
    for name, result, args in (('CreateMutexW', h, [h, b, s]), ('CreateEventW', h, [h, b, b, s]),
                               ('WaitForSingleObject', d, [h, d]), ('ReleaseMutex', b, [h]),
                               ('CloseHandle', b, [h]), ('OpenEventW', h, [d, b, s])):
        f = getattr(k, name)
        f.restype, f.argtypes = result, args
    return k


def _say(line):
    try:
        print(line, flush=True)
    except (OSError, ValueError):
        pass


def _handed(k, mutex):
    """True when a lab script above this process holds `mutex`."""
    for pid in chain():
        if int(pid) != os.getpid():
            e = k.OpenEventW(SYNCHRONIZE, False, f'{mutex}.Holder.{pid}')
            if e:
                k.CloseHandle(e)
                return True
    return False


class _Owner(threading.Thread):
    """A Windows mutex belongs to a thread: this one takes it and gives it back, whichever thread
    of the process asked."""

    def __init__(self, name, wait_s):
        super().__init__(name='realdesk', daemon=True)  # a process that ends holding it abandons it
        self.mutex, self.wait_s = name, wait_s
        self.answered, self.done = threading.Event(), threading.Event()
        self.got = None  # 'free', 'waited', 'handed', or None: not ours

    def run(self):
        try:
            k = _kernel()
            h = k.CreateMutexW(None, False, self.mutex)
            if not h:
                return
            try:
                got, r = 'free', k.WaitForSingleObject(h, 0)
                if r == TIMEOUT:
                    if _handed(k, self.mutex):
                        self.got = 'handed'
                        return
                    _say('waiting for the real desktop: another lab run is using it...')
                    got, r = 'waited', k.WaitForSingleObject(h, int(self.wait_s * 1000))
                if r in (OBJECT_0, ABANDONED):
                    holder = k.CreateEventW(None, True, False, f'{self.mutex}.Holder.{os.getpid()}')
                    self.got = got
                    self.answered.set()
                    self.done.wait()
                    if holder:
                        k.CloseHandle(holder)
                    k.ReleaseMutex(h)
            finally:
                k.CloseHandle(h)
        finally:
            self.answered.set()

    def give_up(self):
        self.done.set()
        self.join(10)


def game_problem():
    """Why the run may not go on after its wait, or None: scripts/ops/game-check.ps1 (exit 0 free,
    3 held). Its -Reason line tells a game (`held: ...`) from a busy PC (`busy: GPU 62%`, no game, #1994).
    A check that cannot run is no yes."""
    try:
        run = subprocess.run(['powershell', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', str(GAME_CHECK), '-Quiet', '-Reason'],
                             capture_output=True, text=True, errors='replace', timeout=120,
                             creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    except (OSError, subprocess.TimeoutExpired) as e:
        return f'the game check did not run ({e})'
    code = run.returncode
    if code == 0:
        return None
    if code != 3:
        return f'the game check failed (exit {code})'
    for line in (run.stdout or '').splitlines():
        if line.startswith('busy: '):
            return f'the PC is busy ({line[len("busy: "):].strip()}), no game'
    return 'a game is running'


def _blocked(why):
    _say(f'BLOCKED: {why}')
    _say('RESULT BLOCKED')
    sys.exit(2)


class Hold:
    """One block's share of the desk; `release` gives it up, once."""

    def __init__(self, name):
        self.name = name

    def release(self):
        name, self.name = self.name, None
        if name is None:
            return
        with _lock:
            held = _held[name]
            held[0] -= 1
            if held[0]:
                return
            del _held[name]
            held[1].give_up()


def acquire(what, name=None, wait_s=WAIT_S, check=game_problem):
    """Takes the real desktop for `what` and returns the Hold. Inside a block of this process that
    holds it already, or of the process that started this one, it is there at once. Ends the run
    BLOCKED (exit 2) when it stays held for `wait_s`, or when after a wait `check` names a reason
    (a game)."""
    if sys.platform != 'win32':
        return Hold(None)
    name = name or lock_name()
    with _lock:
        if name in _held:
            _held[name][0] += 1
            return Hold(name)
        owner = _Owner(name, wait_s)
        owner.start()
        owner.answered.wait(wait_s + 30)
        if owner.got == 'handed':
            return Hold(None)
        if owner.got is None:
            owner.done.set()  # should it still get it, it gives it straight back
            _blocked(f'{what}: the real desktop was not free within {wait_s:.0f} s; run it again later')
        if owner.got == 'waited':
            why = check()
            if why:
                owner.give_up()
                _blocked(f'{what}: {why} (asked again after waiting for the real desktop)')
        _held[name] = [1, owner]
    return Hold(name)


@contextmanager
def real_desktop(what, **how):
    """Holds the real desktop for the block (`acquire`)."""
    hold = acquire(what, **how)
    try:
        yield
    finally:
        hold.release()


def mark_lane(pid):
    """Marks process `pid` as a lab app that uses nothing of the real PC, until the returned
    function is called or this process ends."""
    if sys.platform != 'win32':
        return lambda: None
    k = _kernel()
    h = k.CreateEventW(None, True, False, f'{LANE}{pid}')
    return (lambda: k.CloseHandle(h)) if h else (lambda: None)
