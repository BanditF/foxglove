"""scripts/check_no_console.py: every `Command::new` sets CREATE_NO_WINDOW or is vetted.

    python -m unittest scripts/test_check_no_console.py
"""
import unittest

import check_no_console as lint


NL = chr(10)


class NoConsole(unittest.TestCase):
    def test_the_repo_is_clean(self):
        self.assertEqual(lint.scan(), [])

    def test_a_bare_command_is_a_problem(self):
        self.assertEqual(len(lint.check_text('a.rs', 'let c = Command::new("cmd");\nc.arg("/c");\n')), 1)

    def test_the_flag_or_a_helper_passes(self):
        for body in ('c.creation_flags(0x0800_0000);', 'no_window(&mut c);'):
            self.assertEqual(lint.check_text('a.rs', f'let mut c = Command::new("cmd");\n{body}\n'), [], body)

    def test_a_comment_is_not_a_spawn(self):
        self.assertEqual(lint.check_text('a.rs', '// Command::new("cmd")\n'), [])

    def test_a_flag_on_another_binding_does_not_count(self):
        text = 'let f = || {'+NL+'    let mut c = Command::new("python");'+NL+'    c'+NL+'};'+NL+'let mut g = f();'+NL+'g.creation_flags(8);'+NL
        self.assertEqual(len(lint.check_text('a.rs', text)), 1)

    def test_a_comment_is_not_a_flag(self):
        text = 'let mut c = Command::new("x");'+NL+'// c.creation_flags(0x0800_0000)'+NL+'/// no_window(&mut c)'+NL
        self.assertEqual(len(lint.check_text('a.rs', text)), 1)

    def test_a_flag_chained_from_the_binding_passes(self):
        text = 'let mut c = Command::new("x");'+NL+'c.arg(1)'+NL+'    .creation_flags(1);'+NL
        self.assertEqual(lint.check_text('a.rs', text), [])

    def test_every_allow_entry_has_a_reason(self):
        for key, why in lint.ALLOW.items():
            self.assertTrue(why.strip(), key)


if __name__ == '__main__':
    unittest.main()
