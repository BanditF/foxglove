"""No popup is shown with an activating call (#1655: a popup never takes focus by itself).

Popup code is `app/src/foxglove/popup_window.rs` and every other file under app/src that names
`popup_window::` (a surface built on the popup kit). In those files, outside comments:

- a window is shown only with `SW_SHOWNOACTIVATE`, `SW_SHOWNA` or `SW_HIDE` (never `SW_SHOW`,
  `SW_SHOWNORMAL`, `SW_RESTORE`, ...), and `SetWindowPos` always carries `SWP_NOACTIVATE`
  (and never `SWP_SHOWWINDOW`);
- none of `ViewportCommand::Visible(true)`, `ViewportCommand::Focus`,
  `ViewportCommand::RequestUserAttention`, `with_active(true)`, `bring_to_front`,
  `SetForegroundWindow`, `SetActiveWindow`, `SetFocus`, `BringWindowToTop`, `SwitchToThisWindow`,
  `AllowSetForegroundWindow`, `FlashWindow(Ex)`, `SendInput`, `DeferWindowPos`,
  `SetWindowPlacement`, `AttachThreadInput`, `LockSetForegroundWindow`, `keybd_event`,
  `mouse_event`, `ViewportCommand::Minimized(false)` appears; `Visible(..)` and `with_active(..)`
  take only a literal `false` (a variable could be true);
- a `SetWindowPos(..)` that is a block's last expression (no `;`) is checked too; a `//` inside a
  string is not a comment.

A surface that must take focus (the tray panel, the editor) does it from the user's own click in
its own file, which does not name `popup_window::` for that window.

    python scripts/check_popup_focus.py [--self-test]

Exit 0 when clean, 1 with one line per problem.
"""
import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
SRC = REPO / 'app' / 'src'
KIT = 'app/src/foxglove/popup_window.rs'

BANNED = re.compile(
    r'ViewportCommand::Visible\(\s*(?!false\b)|ViewportCommand::Focus'
    r'|ViewportCommand::RequestUserAttention|ViewportCommand::Minimized\(\s*false'
    r'|with_active\(\s*(?!false\b)|\bbring_to_front\b|\bSetForegroundWindow\b|\bSetActiveWindow\b'
    r'|\bSetFocus\b|\bBringWindowToTop\b|\bSwitchToThisWindow\b|\bAllowSetForegroundWindow\b'
    r'|\bFlashWindow(Ex)?\b|\bSendInput\b|\bSWP_SHOWWINDOW\b|\bDeferWindowPos\b'
    r'|\bSetWindowPlacement\b|\bAttachThreadInput\b|\bLockSetForegroundWindow\b'
    r'|\bkeybd_event\b|\bmouse_event\b'
)
SHOW = re.compile(r'\bShowWindow(?:Async)?\s*\(([^;]*)\)\s*[;)}]?', re.S)
ALLOWED_SHOW = {'SW_SHOWNOACTIVATE', 'SW_SHOWNA', 'SW_HIDE'}
BAD_SW = re.compile(r'\bSW_(?!SHOWNOACTIVATE\b|SHOWNA\b|HIDE\b)\w+')
# A call ends at `;`, or at the `}` / end of text when it is a block's last expression.
POS = re.compile(r'\bSetWindowPos\s*\(([^;]*?)\)\s*(?=[;}]|$)', re.S)


def strip_line(line):
    """The code of one line: a `//` inside a string literal does not start a comment."""
    in_str = False
    i = 0
    while i < len(line):
        c = line[i]
        if in_str:
            if c == '\\':
                i += 1
            elif c == '"':
                in_str = False
        elif c == '"':
            in_str = True
        elif line.startswith('//', i):
            return line[:i]
        i += 1
    return line


def strip_comments(text):
    return '\n'.join(strip_line(line) for line in text.split('\n'))


def check_text(rel, text):
    """Problems in one file's text: (rel, line number, what)."""
    code = strip_comments(text)
    out = []

    def line_of(pos):
        return code.count('\n', 0, pos) + 1

    for m in BANNED.finditer(code):
        out.append((rel, line_of(m.start()), 'activating call: ' + m.group(0)))
    for m in SHOW.finditer(code):
        if m.group(1).count('(') > m.group(1).count(')'):
            continue
        sw = BAD_SW.findall(m.group(1))
        if sw or not any(a in m.group(1) for a in ALLOWED_SHOW):
            out.append((rel, line_of(m.start()), 'ShowWindow without SW_SHOWNOACTIVATE: ' + m.group(0).strip()))
    for m in POS.finditer(code):
        if 'SWP_NOACTIVATE' not in m.group(1):
            out.append((rel, line_of(m.start()), 'SetWindowPos without SWP_NOACTIVATE'))
    return out


def popup_files():
    files = []
    for path in sorted(SRC.rglob('*.rs')):
        rel = path.relative_to(REPO).as_posix()
        text = path.read_text(encoding='utf-8', errors='replace')
        if rel == KIT or 'popup_window::' in text:
            files.append((rel, text))
    return files


def scan():
    problems = []
    files = popup_files()
    if not any(rel == KIT for rel, _ in files):
        problems.append((KIT, 0, 'the popup kit file is missing (this lint guards it)'))
    for rel, text in files:
        problems += check_text(rel, text)
    return problems


def self_test():
    bad = [
        'ShowWindow(h, SW_SHOW);',
        'ShowWindow(hwnd(h), SW_SHOWNORMAL);',
        'ShowWindow(h, SW_RESTORE)',
        'SetWindowPos(h, None, 0, 0, 1, 1, SWP_NOZORDER);',
        'SetWindowPos(h, None, 0, 0, 1, 1, SWP_NOACTIVATE | SWP_SHOWWINDOW);',
        'ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Visible(true));',
        'ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);',
        'crate::foxglove::focus::bring_to_front(h);',
        'SetForegroundWindow(h);',
        'b.with_active(true)',
        'b.with_active(flag)',
        'ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Visible(show));',
        'ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));',
        'unsafe { SetWindowPos(h, None, 0, 0, 1, 1, SWP_NOZORDER) }',
        'fn f() {\n    SetWindowPos(h, None, 0, 0, 1, 1, SWP_NOZORDER)\n}',
        'DeferWindowPos(d, h, None, 0, 0, 1, 1, SWP_NOACTIVATE);',
        'SetWindowPlacement(h, &p);',
        'AttachThreadInput(a, b, true);',
        'LockSetForegroundWindow(1);',
        'keybd_event(0, 0, 0, 0);',
        'mouse_event(0, 0, 0, 0, 0);',
        'let s = "http://x"; SetForegroundWindow(h);',
    ]
    good = [
        'ShowWindow(hwnd(h), SW_SHOWNOACTIVATE);',
        'let _ = ShowWindow(\n    hwnd(h),\n    SW_SHOWNA,\n);',
        'ShowWindow(h, SW_HIDE);',
        'SetWindowPos(h, None, 0, 0, 1, 1,\n    SWP_NOZORDER | SWP_NOACTIVATE);',
        '// bring_to_front(h); SW_SHOW\nlet x = 1;',
        'b.with_active(false).with_visible(false)',
        'ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Visible(false));',
        'unsafe { SetWindowPos(h, None, 0, 0, 1, 1, SWP_NOZORDER | SWP_NOACTIVATE) }',
        'let u = "https://x//y"; // SetForegroundWindow(h)',
        'eprintln!("a // b");',
    ]
    failed = [s for s in bad if not check_text('x.rs', s)]
    failed += [s for s in good if check_text('x.rs', s)]
    for s in failed:
        print('self-test failed on: ' + s)
    return 1 if failed else 0


def main(argv):
    if '--self-test' in argv:
        return self_test()
    problems = scan()
    for rel, line, what in problems:
        print(f'{rel}:{line}: {what}')
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
