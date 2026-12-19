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


def kill_tree(proc):
    if sys.platform == 'win32':
        subprocess.run(['taskkill', '/T', '/F', '/PID', str(proc.pid)], stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW)
    else:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    proc.wait()


def run(seconds, command):
    # same console and handles: output goes where the gate's goes. Off Windows the command leads its
    # own process group, so the limit can kill what it started too.
    proc = subprocess.Popen(command, start_new_session=sys.platform != 'win32')
    try:
        return proc.wait(timeout=seconds)
    except subprocess.TimeoutExpired:
        kill_tree(proc)
        print(f'run_limited: still running after {seconds:g} s, process tree killed: {" ".join(command)}\n'
              'run_limited: the test output above names the tests that "have been running for over 60 seconds"',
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
