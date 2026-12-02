"""scripts/check_popup_focus.py: no popup is shown with an activating call.

    python -m unittest scripts/test_check_popup_focus.py
"""
import unittest

import check_popup_focus as lint


class PopupFocus(unittest.TestCase):
    def test_the_repo_is_clean(self):
        self.assertEqual(lint.scan(), [])

    def test_the_scanner_catches_and_passes(self):
        self.assertEqual(lint.self_test(), 0)

    def test_a_surface_using_the_kit_is_scanned_too(self):
        bad = 'use crate::foxglove::popup_window::Popup;\nShowWindow(h, SW_SHOW);\n'
        self.assertEqual(len(lint.check_text('app/src/foxglove/hud.rs', bad)), 1)

    def test_a_revert_of_the_no_activate_show_is_caught(self):
        text = (lint.REPO / lint.KIT).read_text(encoding='utf-8')
        self.assertEqual(lint.check_text(lint.KIT, text), [])
        self.assertNotEqual(lint.check_text(lint.KIT, text.replace('SW_SHOWNOACTIVATE);', 'SW_SHOW);')), [])
        self.assertNotEqual(lint.check_text(lint.KIT, text.replace('SWP_NOZORDER | SWP_NOACTIVATE,', 'SWP_NOZORDER,', 1)), [])


if __name__ == '__main__':
    unittest.main()
