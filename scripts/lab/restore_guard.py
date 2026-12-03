"""Brings the user's Foxglove back when a lab run dies without doing it (labkit.App).

App stops the user's Foxglove for a run and starts it again on the way out. A run that is killed
(a timeout, a closed terminal, an abort mid-case) never gets there: the d7b5f4f IA abort left the
user without Foxglove for almost five minutes. App starts this guard, detached, right after it
has stopped the user's app and started the test app:

    python -I restore_guard.py <lab pid> <test app pid> <path of the user's foxglove.exe>...

It waits for the lab's process to end (at most GUARD_S, then it says it stopped waiting, with what
is noted so far, and stops, starts and writes nothing), then:
the test app still running is stopped by its own PID (never by name); with no process named
exactly foxglove running, the user's paths are started again, to the tray (`--tray`, so no
window opens; #1528), except a lab build (#1449). After a clean run App has already done both, so
the guard finds Foxglove running and ends without touching anything.

A case that changes a light, the right half's picture, or the real microphone's mute or volume keeps
the way back in a note until it is as it was (labkit.lights_changing). A run that ends with the note
still there has not put it back, and neither does this guard, which writes nothing to the keyboard or
the microphone: it says each item left changed with its way back, and removes the note only once the
log holds all of that.

`foxglove-lab run` keeps the same kind of note under its own PID (crates/foxglove-lab/src/changes.rs)
and starts this guard with test app 0 and no paths: it then stops and starts nothing, and only says
what is left.

The guard runs with no console. What it says (that note, a lab build it did not start, that it stopped
waiting) is added, with the time, to %LOCALAPPDATA%\\Foxglove\\lab-restore.log. After any lab run that
was killed or failed, read that log and follow it.
"""
import ctypes
import os
import subprocess
import sys
import tempfile
import time

GUARD_S = 3 * 3600  # longer than any lab run; then the guard ends on its own
SYNCHRONIZE, PROCESS_TERMINATE, WAIT_TIMEOUT = 0x00100000, 0x0001, 0x102
# What a lab build carries (scripts/foxglove_build_mark.py's ON; this file imports stdlib only,
# and a test keeps the two the same).
LAB_MARK = b'foxglove-build: lab=on'


def is_lab(path):
    """True when the file at `path` says it is a lab build; an unreadable one is not called one."""
    try:
        with open(path, 'rb') as f:
            return LAB_MARK in f.read()
    except OSError:
        return False


def log_line(line):
    """Adds `line`, with the time, to %LOCALAPPDATA%\\Foxglove\\lab-restore.log and returns True. Where
    that cannot be written, nothing is, and it returns False: it never stops a restore."""
    local = os.environ.get('LOCALAPPDATA')
    if not local:
        return False
    try:
        folder = os.path.join(local, 'Foxglove')
        os.makedirs(folder, exist_ok=True)
        with open(os.path.join(folder, 'lab-restore.log'), 'a', encoding='utf-8', errors='backslashreplace') as f:
            f.write(f'{time.strftime("%Y-%m-%d %H:%M:%S")} {line}\n')
    except OSError:
        return False
    return True


def say(line):
    """Logs `line`, and prints it where there is somewhere to print: neither failing stops a
    restore. Returns whether the log has it."""
    logged = log_line(line)
    try:
        print(line, flush=True)
    except (OSError, ValueError):
        pass
    return logged


def lights_note(lab_pid):
    """labkit.lights_note (this file imports stdlib only, and a test keeps the two the same)."""
    return os.path.join(tempfile.gettempdir(), f'foxglove-lab-lights-{lab_pid}.txt')


LEFT_CHANGED = ('A lab run ended without putting back all it changed. This guard writes nothing to the '
                'keyboard or the microphone: each item below may still be as the run left it, with its way back.')


def noted(note):
    """The note's ways back, one a line; None where there is no note to read."""
    try:
        with open(note, encoding='utf-8', errors='replace') as f:
            return [x for x in f.read().splitlines() if x.strip()]
    except OSError:
        return None


def lights_left(lab_pid):
    """Says each thing the ended run had changed and not put back, with its way back. The note goes only
    once the log holds all of that: until then it stays, for another of the run's guards or a person."""
    note = lights_note(lab_pid)
    ways = noted(note)
    if ways is None:
        return
    if ways:
        logged = [say(LEFT_CHANGED)] + [say(way) for way in ways]
        if not all(logged):
            return
    try:
        os.remove(note)
    except OSError:  # another of the run's guards removed it
        pass


def still_running(lab_pid):
    """What the guard says when it stops waiting for a run that hasn't ended. It acts on nothing, and
    the note stays."""
    say(f'Stopped waiting for a lab run after {GUARD_S // 3600} hours. This guard stops, starts and writes '
        'nothing now: if your own Foxglove is not running after the run, start it from the Start menu.')
    for way in noted(lights_note(lab_pid)) or []:
        say(f'Not put back so far: {way}')


def foxglove_running(paths=()):
    """Whether a process named exactly foxglove runs; with `paths`, one from one of those files
    (another lane's lab app is not the user's)."""
    ask = ('(Get-Process -Name foxglove -ErrorAction SilentlyContinue).Path' if paths
           else '@(Get-Process -Name foxglove -ErrorAction SilentlyContinue).Count')
    out = subprocess.run(['powershell', '-NoProfile', '-Command', ask],
                         capture_output=True, text=True, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0)).stdout.strip()
    if paths:
        mine = {p.lower() for p in paths}
        return any(line.strip().lower() in mine for line in out.splitlines())
    return out not in ('', '0')


def users_env():
    """This process's environment without any local API name (#1528): the user's Foxglove serves
    its own name, whatever the lab run had set. (labkit.users_env; this file imports stdlib only.)"""
    return {k: v for k, v in os.environ.items() if k.upper() not in ('FOXGLOVE_PIPE', 'FOXGLOVE_LAB_REALDESK_HELD')}


def main(lab_pid, app_pid, paths):
    k = ctypes.windll.kernel32
    k.OpenProcess.restype = ctypes.c_void_p
    k.WaitForSingleObject.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
    k.TerminateProcess.argtypes = [ctypes.c_void_p, ctypes.c_uint]
    k.CloseHandle.argtypes = [ctypes.c_void_p]
    # Both handles first, while the PIDs are still those processes': a handle keeps naming its
    # process, so a PID Windows hands out again later is never stopped.
    lab = k.OpenProcess(SYNCHRONIZE, False, lab_pid)
    app = k.OpenProcess(SYNCHRONIZE | PROCESS_TERMINATE, False, app_pid)
    if lab:  # an event: the lab's process handle signals when it ends
        gave_up = k.WaitForSingleObject(lab, GUARD_S * 1000) == WAIT_TIMEOUT
        k.CloseHandle(lab)
        if gave_up:
            if app:
                k.CloseHandle(app)
            still_running(lab_pid)
            return
    lights_left(lab_pid)  # before anything below that could fail
    if app:  # the test app the dead run left behind (a clean run stopped it already)
        if k.WaitForSingleObject(app, 0) == WAIT_TIMEOUT:
            k.TerminateProcess(app, 1)
            k.WaitForSingleObject(app, 10_000)
        k.CloseHandle(app)
        time.sleep(1)  # its HID handles go with it
    if paths and not foxglove_running(paths):
        env = users_env()
        for p in paths:
            if is_lab(p):
                say(f'Not starting {p}: it is a lab build. Start your own Foxglove from the Start menu.')
                continue
            subprocess.Popen([p, '--tray'], env=env, creationflags=0x00000008 | 0x00000200)  # detached, own group


if __name__ == '__main__':
    main(int(sys.argv[1]), int(sys.argv[2]), sys.argv[3:])
