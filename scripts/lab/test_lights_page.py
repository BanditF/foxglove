"""What scripts/lab/lights_page.py expects of lights.page, and labkit.colour_effects. The script
runs against the board at import time, so its helpers are taken from its source via AST.

    python -m unittest test_lights_page -v   # from scripts/lab/
"""
import ast
import subprocess
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import labkit  # noqa: E402


def helpers():
    tree = ast.parse(Path(__file__).with_name('lights_page.py').read_text(encoding='utf-8'))
    ns = {'EFFECTS': labkit.UNDERGLOW_EFFECTS}
    keep = [n for n in tree.body
            if (isinstance(n, ast.FunctionDef) and n.name in ('left_effect', 'expected', 'shows', 'matches'))
            or (isinstance(n, ast.Assign) and any(getattr(t, 'id', '').endswith('_CONTROLS') for t in n.targets))]
    exec(compile(ast.Module(keep, []), '<lights_page>', 'exec'), ns)  # noqa: S102
    return ns


PAGE = helpers()
SWIRL = 3


class Expected(unittest.TestCase):
    def test_firmware_that_draws_swirl_in_the_colour_shows_the_colour_row(self):
        want = PAGE['expected'](SWIRL, 0x0B)
        self.assertEqual((want['rainbow'], want['colour_label']), (False, 'Colour'))
        self.assertEqual(want['controls'], dict(PAGE['SOLID_CONTROLS'], speed=True))

    def test_firmware_that_says_none_shows_the_rainbow(self):
        want = PAGE['expected'](SWIRL, 0)
        self.assertEqual((want['rainbow'], want['colour_label']), (True, 'Looks like'))
        self.assertEqual(want['controls'], PAGE['RAINBOW_CONTROLS'])

    def test_solid_stands_still(self):
        self.assertFalse(PAGE['expected'](0, 0x0B)['controls']['speed'])

    def test_the_old_rainbow_page_no_longer_matches_a_colour_swirl(self):
        state = [dict(effect=SWIRL)] * 2
        old = dict(PAGE['expected'](SWIRL, 0))
        self.assertTrue(PAGE['matches'](old, state, 0))
        self.assertFalse(PAGE['matches'](old, state, 0x0B))
        self.assertFalse(PAGE['matches'](None, state, 0))


class ColourEffects(unittest.TestCase):
    def read(self, out):
        done = subprocess.CompletedProcess(['lab'], 0, stdout=out, stderr='')
        with mock.patch.object(subprocess, 'run', return_value=done), mock.patch.object(labkit, 'tool', lambda p: p):
            return labkit.colour_effects('lab', {})

    def test_the_bits_the_keyboard_says(self):
        self.assertEqual(self.read('RGB_STATE: RgbState { halves: [], colour_effects: Some(11) }\n'), 11)

    def test_firmware_that_says_none(self):
        self.assertEqual(self.read('RGB_STATE: RgbState { halves: [], colour_effects: None }\n'), 0)

    def test_no_answer_is_not_a_zero(self):
        self.assertIsNone(self.read(''))
        self.assertIsNone(self.read('RGB_STATE: RgbState { halves: [] }\n'))


if __name__ == '__main__':
    unittest.main()
