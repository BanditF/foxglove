"""Which side a wrong typed character came from (#1566): a keyboard hook kept up while a typing step
runs.

foxglove-lab sends each tap once (one press, one release, no resend), so an extra or missing
character comes from the keyboard, from other input, or from the PC after the key arrived. The hook
tells those apart: it notes each press and release of the letters the step types, and whether
software injected it. Other keys are only counted, never named or kept. A hook that can't start
changes nothing about the step; the verdict then says it can't tell.

    with Trace('qpfj') as trace:
        ...type...
    lines = verdict(text_the_sink_read, 'qpfj', trace)
"""
import ctypes
import threading
import time
from ctypes import wintypes

LIMIT_S = 60  # the hook goes away after this long, even if the step never ends
WH_KEYBOARD_LL, LLKHF_INJECTED = 13, 0x10
WM_QUIT, WM_KEYDOWN, WM_SYSKEYDOWN, WM_TIMER = 0x12, 0x100, 0x104, 0x113


class Trace:
    def __init__(self, letters):
        self.codes = {ord(c.upper()): c for c in letters.lower()}
        self.events, self.others, self.others_injected, self.error = [], 0, 0, None
        self._ready, self._thread, self._tid, self._user32 = threading.Event(), None, None, None
        self._stop = threading.Event()  # set when the step ends: no hook goes up after that
        self._start = time.monotonic()

    def see(self, vk, down, injected):
        """One key event."""
        key = self.codes.get(vk)
        if key is None:
            self.others += bool(down)
            self.others_injected += bool(down and injected)
            return
        self.events.append({'ms': round((time.monotonic() - self._start) * 1000), 'key': key,
                            'down': bool(down), 'injected': bool(injected)})

    def __enter__(self):
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()
        if not self._ready.wait(5):
            self.error = 'the keyboard hook did not start within 5 s'
        return self

    def __exit__(self, *exc):
        # Set before _tid is read: a thread still starting then sees it, and one already past that
        # check has its _tid and message queue, so the WM_QUIT reaches it.
        self._stop.set()
        if self._tid and self._thread.is_alive():
            self._user32.PostThreadMessageW(self._tid, WM_QUIT, 0, 0)
        self._thread.join(5)
        return False

    def _run(self):
        """The hook's own thread: a low-level hook is called through its message loop."""
        try:
            user32 = self._user32 = ctypes.WinDLL('user32', use_last_error=True)
            kernel32 = ctypes.WinDLL('kernel32', use_last_error=True)
            result = ctypes.c_ssize_t
            proc_t = ctypes.WINFUNCTYPE(result, ctypes.c_int, wintypes.WPARAM, wintypes.LPARAM)

            class KeyInfo(ctypes.Structure):  # KBDLLHOOKSTRUCT
                _fields_ = [('vk', ctypes.c_uint32), ('scan', ctypes.c_uint32), ('flags', ctypes.c_uint32),
                            ('time', ctypes.c_uint32), ('extra', ctypes.c_size_t)]

            message = ctypes.POINTER(wintypes.MSG)
            user32.SetWindowsHookExW.argtypes = [ctypes.c_int, proc_t, wintypes.HINSTANCE, wintypes.DWORD]
            user32.SetWindowsHookExW.restype = wintypes.HHOOK
            user32.CallNextHookEx.argtypes = [wintypes.HHOOK, ctypes.c_int, wintypes.WPARAM, wintypes.LPARAM]
            user32.CallNextHookEx.restype = result
            user32.UnhookWindowsHookEx.argtypes = [wintypes.HHOOK]
            user32.PeekMessageW.argtypes = [message, wintypes.HWND, wintypes.UINT, wintypes.UINT, wintypes.UINT]
            user32.GetMessageW.argtypes = [message, wintypes.HWND, wintypes.UINT, wintypes.UINT]
            user32.PostThreadMessageW.argtypes = [wintypes.DWORD, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
            user32.SetTimer.argtypes = [wintypes.HWND, ctypes.c_size_t, wintypes.UINT, ctypes.c_void_p]
            user32.SetTimer.restype = ctypes.c_size_t
            kernel32.GetModuleHandleW.argtypes = [wintypes.LPCWSTR]
            kernel32.GetModuleHandleW.restype = wintypes.HMODULE

            def on_key(code, wparam, lparam):
                try:
                    if code == 0:
                        info = KeyInfo.from_address(lparam)
                        self.see(info.vk, wparam in (WM_KEYDOWN, WM_SYSKEYDOWN), info.flags & LLKHF_INJECTED)
                except Exception as e:  # the key must reach the PC whatever happens here
                    self.error = f'the keyboard hook failed: {e}'
                return user32.CallNextHookEx(None, code, wparam, lparam)

            proc = proc_t(on_key)
            msg = wintypes.MSG()
            user32.PeekMessageW(ctypes.byref(msg), None, 0, 0, 0)  # makes the queue WM_QUIT is posted to
            self._tid = kernel32.GetCurrentThreadId()
            if self._stop.is_set():
                return  # the step ended while this thread was starting
            hook = user32.SetWindowsHookExW(WH_KEYBOARD_LL, proc, kernel32.GetModuleHandleW(None), 0)
            if not hook:
                raise OSError(f'SetWindowsHookExW failed, error {ctypes.get_last_error()}')
            try:
                if not user32.SetTimer(None, 0, LIMIT_S * 1000, None):  # without it, no time limit
                    raise OSError(f'SetTimer failed, error {ctypes.get_last_error()}')
                self._ready.set()
                while user32.GetMessageW(ctypes.byref(msg), None, 0, 0) > 0:
                    if msg.message == WM_TIMER:
                        self.error = f'the keyboard hook stopped at its {LIMIT_S} s limit, before the step ended'
                        break
            finally:
                user32.UnhookWindowsHookEx(hook)
        except Exception as e:
            self.error = f'no keyboard hook: {e}'
        finally:
            self._ready.set()


def verdict(text, expect, trace):
    """Lines saying where `text` (what the sink read) came to differ from `expect`."""
    expect = expect.lower()
    if trace.error:
        return [f"can't tell the script, the keyboard and the PC apart: {trace.error}"]
    if not trace.events and not trace.others_injected and set(text.lower()) & set(expect):
        return ["can't tell the script, the keyboard and the PC apart: the hook saw none of the typed letters"]
    lines = []
    injected = trace.others_injected + sum(e['down'] and e['injected'] for e in trace.events)
    if injected:
        lines.append(f'host input: software on this PC injected {injected} key press(es) during the step')
    if trace.others > trace.others_injected:
        lines.append(f'other input: {trace.others - trace.others_injected} press(es) of keys the step never '
                     'types, from this or another keyboard')
    for key in dict.fromkeys(expect):
        presses = repeats = injected = 0
        held = False
        for e in (e for e in trace.events if e['key'] == key):
            if e['injected']:
                injected += e['down']
            elif e['down']:
                repeats += held
                presses += not held
                held = True
            else:
                held = False
        want, got = expect.count(key), text.lower().count(key)
        if presses > want:
            lines.append(f'{key}: {presses} separate presses reached the PC for {want} tap(s); the script sends '
                         'each tap once, so the keyboard side sent more (or another keyboard typed it)')
        elif presses < want:
            lines.append(f"{key}: {presses} press(es) reached the PC for {want} tap(s): the lab's press never "
                         'reached the keyboard, or the keyboard or split link dropped it')
        if repeats:
            lines.append(f'{key}: {repeats} auto-repeat(s) with no release between: the release came late or was lost')
        if held:
            lines.append(f'{key}: no release seen')
        arrived = presses + repeats + injected
        if got != arrived:
            lines.append(f'{key}: {arrived} reached the PC but the sink read {got}: the difference arose on this '
                         'PC, after the keyboard')
    if not lines and text != expect:
        order = ''.join(e['key'] for e in trace.events if e['down'])
        if order != expect:
            lines.append(f'the keys reached the PC in the order "{order}": it changed on the keyboard side')
        else:
            lines.append(f'every key reached the PC once and in order, yet the sink read "{text}": it changed '
                         'on this PC')
    return lines
