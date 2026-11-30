"""keytrace.py with no real hook: events are fed in by hand, and the hook thread runs on a faked
user32.

    python -m unittest test_keytrace -v
"""
import ctypes
import sys
import threading
import unittest
import unittest.mock as mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import keytrace  # noqa: E402


def trace(keys='qpfj'):
    """A trace that saw each of `keys` pressed and released."""
    t = keytrace.Trace('qpfj')
    for key in keys:
        tap(t, key)
    return t


def tap(t, key, injected=False):
    t.see(ord(key.upper()), True, injected)
    t.see(ord(key.upper()), False, injected)


def said(text, t):
    return '\n'.join(keytrace.verdict(text, 'qpfj', t))


class Seen(unittest.TestCase):
    def test_only_the_typed_letters_are_kept(self):
        t = trace('qpfj')
        tap(t, 'x')
        tap(t, 'z', injected=True)
        self.assertEqual({e['key'] for e in t.events}, set('qpfj'))
        self.assertEqual((len(t.events), t.others, t.others_injected), (8, 2, 1))


class Verdict(unittest.TestCase):
    def test_a_second_press_is_the_keyboard_side(self):
        out = said('qpfjj', trace('qpfjj'))
        self.assertIn('j: 2 separate presses reached the PC for 1 tap(s)', out)
        self.assertIn('keyboard side', out)
        self.assertNotIn('after the keyboard', out)

    def test_an_extra_character_the_keyboard_never_sent_arose_on_the_pc(self):
        out = said('qpfjj', trace())
        self.assertIn('j: 1 reached the PC but the sink read 2', out)
        self.assertIn('after the keyboard', out)
        self.assertNotIn('keyboard side', out)

    def test_injected_input_is_the_hosts(self):
        t = trace()
        tap(t, 'j', injected=True)
        out = said('qpfjj', t)
        self.assertIn('host input: software on this PC injected 1', out)
        self.assertNotIn('keyboard side', out)
        self.assertNotIn('after the keyboard', out)

    def test_injected_text_without_a_key_code_is_the_hosts_too(self):
        t = trace()
        t.see(0xE7, True, True)  # VK_PACKET: injected text
        self.assertIn('host input', said('qpfjj', t))
        self.assertNotIn('other input', said('qpfjj', t))

    def test_a_key_that_never_arrived(self):
        out = said('qpf', trace('qpf'))
        self.assertIn('j: 0 press(es) reached the PC for 1 tap(s)', out)
        self.assertIn('dropped', out)

    def test_auto_repeat_is_a_late_release_not_a_second_press(self):
        t = trace('qpf')
        t.see(ord('J'), True, False)
        t.see(ord('J'), True, False)
        t.see(ord('J'), False, False)
        out = said('qpfjj', t)
        self.assertIn('j: 1 auto-repeat(s)', out)
        self.assertNotIn('separate presses', out)
        self.assertNotIn('after the keyboard', out)

    def test_no_release(self):
        t = trace('qpf')
        t.see(ord('J'), True, False)
        self.assertIn('j: no release seen', said('qpfjj', t))

    def test_another_key(self):
        t = trace()
        tap(t, 'x')
        self.assertIn('other input: 1 press(es)', said('qpfjx', t))

    def test_the_order(self):
        self.assertIn('keyboard side', said('qfpj', trace('qfpj')))
        self.assertIn('changed on this PC', said('qfpj', trace('qpfj')))

    def test_a_hook_that_saw_nothing_or_failed_tells_nothing_apart(self):
        self.assertIn("can't tell", said('qpfjj', keytrace.Trace('qpfj')))
        t = trace('qpfjj')
        t.error = 'no keyboard hook: denied'
        self.assertEqual(len(keytrace.verdict('qpfjj', 'qpfj', t)), 1)
        self.assertIn('denied', said('qpfjj', t))


class Hook(unittest.TestCase):
    """The hook thread against a fake Windows: nothing is installed."""

    def run_hook(self, messages, hook=1, timer=1, starting=None):
        user32, kernel32 = mock.MagicMock(), mock.MagicMock()
        trace = keytrace.Trace('qpfj')

        def thread_id():
            if starting:
                starting(trace)
            return 7

        kernel32.GetCurrentThreadId.side_effect = thread_id
        user32.SetTimer.return_value = timer
        user32.SetWindowsHookExW.return_value = hook
        user32.CallNextHookEx.return_value = 0
        user32.GetMessageW.side_effect = lambda ref, *a: messages(user32, ref._obj)
        dlls = {'user32': user32, 'kernel32': kernel32}
        with mock.patch.object(ctypes, 'WinDLL', lambda name, **kw: dlls[name], create=True), \
                mock.patch.object(ctypes, 'WINFUNCTYPE', ctypes.CFUNCTYPE, create=True), \
                mock.patch.object(ctypes, 'get_last_error', lambda: 5, create=True):
            with trace as t:
                t._thread.join(5)
        return t, user32

    def test_an_event_reaches_the_trace_and_is_passed_on(self):
        def messages(user32, msg):
            proc = user32.SetWindowsHookExW.call_args[0][1]
            info = (ctypes.c_uint32 * 8)(ord('J'), 0, keytrace.LLKHF_INJECTED)
            proc(0, keytrace.WM_KEYDOWN, ctypes.addressof(info))
            return 0  # WM_QUIT

        t, user32 = self.run_hook(messages)
        self.assertIsNone(t.error)
        self.assertEqual([(e['key'], e['down'], e['injected']) for e in t.events], [('j', True, True)])
        user32.CallNextHookEx.assert_called_once()
        user32.UnhookWindowsHookEx.assert_called_once_with(1)

    def test_the_time_limit_takes_the_hook_down(self):
        def messages(user32, msg):
            msg.message = keytrace.WM_TIMER
            return 1

        t, user32 = self.run_hook(messages)
        self.assertIn('limit', t.error)
        user32.UnhookWindowsHookEx.assert_called_once_with(1)

    def test_a_hook_windows_refuses_is_reported(self):
        t, user32 = self.run_hook(lambda *a: 0, hook=None)
        self.assertIn('error 5', t.error)
        user32.GetMessageW.assert_not_called()

    def test_no_time_limit_means_no_hook(self):
        t, user32 = self.run_hook(lambda *a: 0, timer=0)
        self.assertIn('SetTimer failed, error 5', t.error)
        user32.GetMessageW.assert_not_called()
        user32.UnhookWindowsHookEx.assert_called_once_with(1)

    def test_a_step_that_ended_during_the_start_gets_no_hook(self):
        # __exit__ ran while the thread had no id yet, so it could post nothing.
        t, user32 = self.run_hook(lambda *a: 0, starting=lambda t: t._stop.set())
        user32.SetWindowsHookExW.assert_not_called()
        user32.GetMessageW.assert_not_called()

    def test_the_end_of_the_step_posts_quit_to_a_running_hook(self):
        quit_posted = threading.Event()
        user32, kernel32 = mock.MagicMock(), mock.MagicMock()
        kernel32.GetCurrentThreadId.return_value = 7
        user32.PostThreadMessageW.side_effect = lambda *a: quit_posted.set()
        user32.GetMessageW.side_effect = lambda *a: 0 if quit_posted.wait(5) else -1
        dlls = {'user32': user32, 'kernel32': kernel32}
        with mock.patch.object(ctypes, 'WinDLL', lambda name, **kw: dlls[name], create=True), \
                mock.patch.object(ctypes, 'WINFUNCTYPE', ctypes.CFUNCTYPE, create=True):
            with keytrace.Trace('qpfj') as t:
                self.assertTrue(t._thread.is_alive())
        self.assertFalse(t._thread.is_alive())
        user32.PostThreadMessageW.assert_called_once_with(7, keytrace.WM_QUIT, 0, 0)
        user32.UnhookWindowsHookEx.assert_called_once()

    def test_no_windows_at_all_is_reported_and_the_step_still_runs(self):
        with mock.patch.object(ctypes, 'WinDLL', mock.Mock(side_effect=OSError('no user32')), create=True):
            with keytrace.Trace('qpfj') as t:
                ran = True
        self.assertTrue(ran)
        self.assertIn('no user32', t.error)


if __name__ == '__main__':
    unittest.main()
