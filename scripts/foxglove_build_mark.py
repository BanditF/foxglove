"""Whether a foxglove.exe is a lab build (#1449). The app carries one line saying whether it was
built with the `lab-hooks` feature (app/src/foxglove/build_mark.rs, BUILD_MARK). A lab build is for
tests: it is never released, installed or started again as the user's app. This only reads the
file: it never runs it.

    python scripts/foxglove_build_mark.py is-lab <path to foxglove.exe>
        Prints nothing. Exit 0: a lab build. 3: not one (an older build without the line too).
        2: the file cannot be read. Any other exit code means the question was not answered.

    python scripts/foxglove_build_mark.py release-ok <path to foxglove.exe>
        For a new release build. Exit 0 when it carries the `off` line and not the `on` line;
        1 with the reason otherwise.
"""
import sys
from pathlib import Path

ON = b'foxglove-build: lab=on'
OFF = b'foxglove-build: lab=off'
LAB, UNKNOWN, NOT_LAB = 0, 2, 3  # is-lab's answers; 1 stays what a script that failed exits with


def refusal(path):
    """What a script says instead of starting the lab build at `path`."""
    return f'Not starting {path}: it is a lab build. Start your own Foxglove from the Start menu.'


def is_lab_file(path):
    """True when the file at `path` says it is a lab build. A file that cannot be read is not
    called one, so giving the user's app back never stops over it."""
    try:
        return ON in Path(path).read_bytes()
    except OSError:
        return False


def release_problem(data):
    """Why `data` (the exe's bytes) is not a new release build, or None."""
    if ON in data:
        return 'it is a lab build. Build it again without --features lab-hooks, then check that file.'
    if OFF not in data:
        return ('it does not say which build it is. Build foxglove.exe from the current source, '
                'then check that file.')
    return None


def main(argv):
    if len(argv) != 3 or argv[1] not in ('is-lab', 'release-ok'):
        print(__doc__)
        return UNKNOWN
    question, path = argv[1], argv[2]
    try:
        data = Path(path).read_bytes()
    except OSError as e:
        if question == 'is-lab':
            return UNKNOWN
        print(f'{path}: cannot be read ({e}). Check the path, then run this check again.')
        return 1
    if question == 'is-lab':
        return LAB if ON in data else NOT_LAB
    why = release_problem(data)
    if why:
        print(f'{path}: {why}')
        return 1
    print(f'{path}: not a lab build')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
