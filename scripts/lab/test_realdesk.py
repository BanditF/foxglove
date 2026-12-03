"""scripts/lab/realdesk.py (the real desktop's lock) and how the lab lanes use it. Window-free:
mutexes and events of test names, child Pythons with no window; no app, no input, no game check.

    python -m unittest scripts/lab/test_realdesk.py
"""
import contextlib
import io
import os
import subprocess
import sys
import threading
import unittest
from pathlib import Path
from unittest import mock

LAB = Path(__file__).resolve().parent
os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
sys.path.insert(0, str(LAB))
import labkit  # noqa: E402
import realdesk  # noqa: E402
import restore_guard  # noqa: E402

WINDOWS = sys.platform == 'win32'
NO_WINDOW = getattr(subprocess, 'CREATE_NO_WINDOW', 0)
# A child that holds the mutex argv[1] until its stdin closes.
HOLDER = ('import sys; sys.path.insert(0, sys.argv[2]); import realdesk\n'
          'h = realdesk.acquire("child", name=sys.argv[1]); print("held", flush=True); sys.stdin.read(); h.release()')
# A child that takes it with no patience and says how that went.
TAKER = ('import sys; sys.path.insert(0, sys.argv[2]); import realdesk\n'
         'realdesk.acquire("child", name=sys.argv[1], wait_s=0.2, check=lambda: None); print("took", flush=True)')


def name(tag):
    return f'{realdesk.NAME}.test{os.getpid()}.{tag}'


def child(code, mutex, env=None):
    return subprocess.Popen([sys.executable, '-c', code, mutex, str(LAB)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            text=True, env=env, creationflags=NO_WINDOW)


def stranger():
    """An environment of a process that no lab script above it started."""
    return {k: v for k, v in os.environ.items() if k != realdesk.HELD}


@contextlib.contextmanager
def held_elsewhere(test, mutex):
    """Another process, not above or below this one, holds `mutex` for the block."""
    p = child(HOLDER, mutex, env=stranger())
    try:
        test.assertEqual(p.stdout.readline().strip(), 'held')
        yield p
    finally:
        if p.poll() is None:
            p.stdin.close()
            p.wait(30)
        p.stdout.close()


class Names(unittest.TestCase):
    def test_a_test_process_never_locks_the_labs_own_mutex(self):
        self.assertNotEqual(realdesk.lock_name(), realdesk.NAME)
        self.assertTrue(realdesk.lock_name().startswith(realdesk.NAME + '.test'))
        self.assertEqual(realdesk.NAME, r'Local\Foxglove.Lab.RealDesk')

    def test_this_process_is_in_the_chain_its_children_inherit(self):
        self.assertEqual(realdesk.chain()[-1], str(os.getpid()))

    def test_the_lab_tool_takes_the_same_desk(self):
        tool = (LAB.parents[1] / 'crates' / 'foxglove-lab' / 'src' / 'desk.rs').read_text(encoding='utf-8')
        for word in (realdesk.NAME, realdesk.HELD, '.Holder.', 'game-check.ps1'):
            self.assertIn(word, tool)

    def test_the_users_app_is_started_without_the_chain(self):
        with mock.patch.dict(os.environ, {realdesk.HELD: '1,2', 'FOXGLOVE_PIPE': 'x'}):
            for env in (labkit.users_env(), restore_guard.users_env()):
                self.assertNotIn(realdesk.HELD, env)
                self.assertNotIn('FOXGLOVE_PIPE', env)


@unittest.skipUnless(WINDOWS, 'named mutexes are Windows')
class Lock(unittest.TestCase):
    def take(self, mutex, **how):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            try:
                return realdesk.acquire('a case', name=mutex, **how), out.getvalue()
            except SystemExit as e:
                return e.code, out.getvalue()

    def free_for_others(self, mutex):
        p = child(TAKER, mutex, env=stranger())
        said, _ = p.communicate(timeout=60)
        return 'took' in said

    def test_nested_blocks_share_one_hold_and_the_last_release_frees_it(self):
        m = name('nest')
        a, _ = self.take(m)
        b, _ = self.take(m)
        a.release()
        a.release()  # twice is once
        self.assertFalse(self.free_for_others(m))
        t = threading.Thread(target=b.release)  # any thread may give it back
        t.start()
        t.join(30)
        self.assertTrue(self.free_for_others(m))

    def test_a_desk_that_stays_taken_ends_the_run_blocked(self):
        m = name('busy')
        with held_elsewhere(self, m):
            code, said = self.take(m, wait_s=0.2, check=lambda: self.fail('no check without the desk'))
        self.assertEqual(code, 2)
        self.assertIn('waiting for the real desktop', said)
        self.assertIn('RESULT BLOCKED', said)
        self.assertTrue(self.free_for_others(m), 'a run that gave up holds nothing')

    def wait_then_free(self, m, **how):
        """Takes `m` while another process holds it and lets go once this one is waiting."""
        with held_elsewhere(self, m) as p:
            waiting = threading.Event()
            say = realdesk._say

            def said(line):
                say(line)
                if line.startswith('waiting'):
                    waiting.set()

            def let_go():
                waiting.wait(30)
                p.stdin.close()

            t = threading.Thread(target=let_go)
            t.start()
            with mock.patch.object(realdesk, '_say', said):
                got = self.take(m, wait_s=30, **how)
            t.join(30)
            self.assertTrue(waiting.is_set())
        return got

    def test_after_a_wait_the_game_check_is_asked_and_a_game_refuses(self):
        m = name('game')
        asked = []
        code, said = self.wait_then_free(m, check=lambda: asked.append(1) or 'a game is running')
        self.assertEqual((code, asked), (2, [1]))
        self.assertIn('a game is running', said)
        self.assertTrue(self.free_for_others(m))
        hold, _ = self.wait_then_free(m, check=lambda: None)
        self.assertIsInstance(hold, realdesk.Hold)
        hold.release()

    def test_a_free_desk_asks_no_second_check(self):
        hold, _ = self.take(name('free'), check=lambda: self.fail('the case asked before it started'))
        hold.release()

    def test_a_holder_that_was_killed_leaves_the_desk_to_the_next(self):
        m = name('abandoned')
        k = realdesk._kernel()
        keep = k.CreateMutexW(None, False, m)  # the mutex outlives the killed holder: abandoned
        try:
            with held_elsewhere(self, m) as p:
                p.kill()
                p.wait(30)
            hold, _ = self.take(m, wait_s=5, check=lambda: None)
            self.assertIsInstance(hold, realdesk.Hold)
            hold.release()
        finally:
            k.CloseHandle(keep)

    def test_a_tool_the_holder_starts_works_in_its_turn(self):
        m = name('handed')
        early = dict(os.environ)  # copied before the hold, as a lab app's environment is
        hold, _ = self.take(m)
        try:
            p = child(TAKER, m, env=early)
            said, _ = p.communicate(timeout=60)
            self.assertEqual((p.returncode, said.strip()), (0, 'took'))
            self.assertFalse(self.free_for_others(m), 'anyone else waits')
        finally:
            hold.release()

    def test_a_lane_mark_is_what_the_stop_filter_looks_for(self):
        done = realdesk.mark_lane(os.getpid())
        k = realdesk._kernel()
        try:
            e = k.OpenEventW(realdesk.SYNCHRONIZE, False, f'{realdesk.LANE}{os.getpid()}')
            self.assertTrue(e)
            k.CloseHandle(e)
            self.assertIn(realdesk.LANE, realdesk.NOT_A_LANE)
            ask = f'@(Get-Process -Id {os.getpid()} | {realdesk.NOT_A_LANE}).Count'
            count = lambda: subprocess.run(['powershell', '-NoProfile', '-NonInteractive', '-Command', ask], capture_output=True,
                                           text=True, timeout=60, creationflags=NO_WINDOW).stdout.strip()
            self.assertEqual(count(), '0')
        finally:
            done()
        self.assertEqual(count(), '1')


class Lanes(unittest.TestCase):
    """labkit.App: which runs stop the user's app."""

    def run_app(self, **asked):
        scripts, marks = [], []
        with mock.patch.dict(os.environ, {'FOXGLOVE_LAB_REAL_KEYBOARD': '1'}), \
             mock.patch.object(labkit, 'require_app_ok'), mock.patch.object(labkit, 'require_lab_build'), \
             mock.patch.object(labkit, 'ps', lambda s, **k: scripts.append(s) or ''), \
             mock.patch.object(labkit, 'kill') as kill, mock.patch.object(labkit, 'give_back', return_value=[]), \
             mock.patch.object(labkit.time, 'sleep'), mock.patch.object(labkit, 'start_guard'), \
             mock.patch.object(labkit.subprocess, 'Popen', return_value=mock.MagicMock(pid=77)), \
             mock.patch.object(realdesk, 'mark_lane', lambda pid: marks.append(pid) or (lambda: marks.append('gone'))), \
             mock.patch.object(realdesk, 'acquire') as acquire:
            app = labkit.App(sys.executable, 'cfg', plugins=('mic-mute',), **asked)
            app.__enter__()
            app.stop()
            app.restore()
        return app, scripts, [c.args[0] for c in kill.call_args_list], acquire, marks

    def test_a_case_that_asks_for_nothing_real_stops_nothing_of_the_users(self):
        app, scripts, killed, acquire, marks = self.run_app()
        self.assertFalse(app.desk)
        self.assertEqual((scripts, killed, app.previous), ([], [], []))
        acquire.assert_not_called()
        self.assertEqual(marks, [77, 'gone'])

    def test_a_case_on_the_real_desktop_takes_it_and_spares_other_lanes(self):
        app, scripts, killed, acquire, marks = self.run_app(real_keyboard=True)
        self.assertTrue(app.desk)
        self.assertIn('Stop-Process', scripts[0])
        self.assertIn(realdesk.NOT_A_LANE, scripts[0])
        self.assertIn('mic-mute', killed)
        acquire.assert_called_once()
        acquire.return_value.release.assert_called_once()
        self.assertEqual(marks, [])

    def test_the_guard_gives_the_users_app_back_beside_another_lanes_copy(self):
        def answer(text):
            return mock.patch.object(restore_guard.subprocess, 'run', return_value=mock.Mock(stdout=text))
        with answer('C:\\lab\\foxglove.exe\n'):
            self.assertFalse(restore_guard.foxglove_running(['C:\\own\\foxglove.exe']))
        with answer('C:\\lab\\foxglove.exe\r\nC:\\OWN\\Foxglove.exe\n'):
            self.assertTrue(restore_guard.foxglove_running(['C:\\own\\foxglove.exe']))


if __name__ == '__main__':
    unittest.main()
