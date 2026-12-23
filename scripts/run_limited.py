"""Run a command under a wall-clock limit, so a test that hangs fails the gate instead of running
forever (#2093): `python scripts/run_limited.py SECONDS command args...`.

The command inherits this process's console and handles. It ends with its own exit code; past the
limit its whole process tree is killed and the exit code is 124. FOXGLOVE_TEST_LIMIT_S replaces
SECONDS (a slow or very busy machine). The limit is for the run alone: build first
(`cargo test --no-run`), so compiling never counts against it.
"""
import os
import signal
import subprocess
import sys

TIMED_OUT = 124


CLEANUP_S = 10  # each cleanup step is bounded by this: up to two taskkills and the exit wait, so ~3 x this in all
TREE_KILLED, ROOT_KILLED, NOT_CONFIRMED = 'tree', 'root', 'unconfirmed'


def _taskkill(pid, timeout):
    """One `taskkill /T /F`: True when it reported success, False on a nonzero code, a stall past
    `timeout` or a missing binary (the caller falls back; this never raises or hangs)."""
    try:
        r = subprocess.run(['taskkill', '/T', '/F', '/PID', str(pid)], stdout=subprocess.DEVNULL,
                           stderr=subprocess.DEVNULL, timeout=timeout,
                           creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    except (subprocess.TimeoutExpired, OSError):
        return False
    return r.returncode == 0


def kill_tree(proc, grace=CLEANUP_S):
    """Kill proc and what it started, never blocking longer than about 3 * grace. True when the
    whole tree is confirmed gone (TREE_KILLED); ROOT_KILLED when taskkill failed and only the process
    itself was killed (children may survive); NOT_CONFIRMED when it may still be running."""
    state = TREE_KILLED
    if sys.platform == 'win32':
        # taskkill /T /F, retried once; if both fail kill the process itself (the tree may survive).
        if not (_taskkill(proc.pid, grace) or _taskkill(proc.pid, grace)):
            state = ROOT_KILLED
            try:
                proc.kill()
            except OSError:
                pass
    else:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        except OSError:
            state = ROOT_KILLED
            proc.kill()
    try:
        proc.wait(timeout=grace)
    except subprocess.TimeoutExpired:
        return NOT_CONFIRMED
    return state


def run(seconds, command):
    # same console and handles: output goes where the gate's goes. Off Windows the command leads its
    # own process group, so the limit can kill what it started too.
    proc = subprocess.Popen(command, start_new_session=sys.platform != 'win32')
    try:
        return proc.wait(timeout=seconds)
    except subprocess.TimeoutExpired:
        state = kill_tree(proc)
        if state == TREE_KILLED:
            print(f'run_limited: still running after {seconds:g} s, process tree killed: {" ".join(command)}\n'
                  'run_limited: the test output above names the tests that "have been running for over 60 seconds"',
                  file=sys.stderr, flush=True)
        elif state == ROOT_KILLED:
            print(f'run_limited: still running after {seconds:g} s; killed the process (pid {proc.pid}) but could '
                  f'NOT confirm its children are gone (taskkill failed): {" ".join(command)}\n'
                  'run_limited: inspect and kill the children before another job uses its resources',
                  file=sys.stderr, flush=True)
        else:
            print(f'run_limited: still running after {seconds:g} s and could NOT confirm the process tree is '
                  f'gone (pid {proc.pid}, taskkill failed or stalled): {" ".join(command)}\n'
                  'run_limited: inspect and kill that process before another job uses its resources',
                  file=sys.stderr, flush=True)
        return TIMED_OUT
    except KeyboardInterrupt:
        kill_tree(proc)
        raise


def main(argv):
    if len(argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    return run(float(os.environ.get('FOXGLOVE_TEST_LIMIT_S') or argv[0]), argv[1:])


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
