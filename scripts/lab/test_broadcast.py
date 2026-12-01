"""Pure helper functions from broadcast and its labkit dependencies, tested without GUI/network/keyboard.

- secret(): the environment variables and subprocess args it constructs for plugin_secret.ps1;
- same(): comparing two RGB_STATE readings (used for "lights as before" checks);
- hue_is(): the hue predicate with a tolerance (used throughout broadcast's state checks).
"""

import ast
import sys
import unittest
from pathlib import Path
from unittest.mock import MagicMock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))

import labkit  # noqa: E402
import obs_mock  # noqa: E402


def _load_secret():
    """Extract only the secret() function from broadcast.py via AST (avoids all module-level side effects)."""
    src = Path(__file__).resolve().parent / 'broadcast.py'
    tree = ast.parse(src.read_text(encoding='utf-8'))
    for node in ast.iter_child_nodes(tree):
        if isinstance(node, ast.FunctionDef) and node.name == 'secret':
            code = compile(ast.Module(body=[node], type_ignores=[]), '<broadcast>', 'exec')
            ns = {'subprocess': MagicMock(), 'os': __import__('os'),
                  'HERE': Path(__file__).resolve().parent,
                  'PLUGIN': 'org.foxglove.broadcast-status'}
            exec(code, ns)
            return ns['secret'], ns['subprocess']


class Secret(unittest.TestCase):
    def test_sets_the_foxglove_lab_secret_in_env(self):
        secret, mock_subproc = _load_secret()
        secret('get', 'my-pass')  # mock never raises
        self.assertEqual(mock_subproc.run.call_args_list[0].kwargs['env']['FOXGLOVE_LAB_SECRET'], 'my-pass')

    def test_clears_secret_when_value_is_none(self):
        secret, mock_subproc = _load_secret()
        secret('delete')  # value=None → ''
        self.assertEqual(mock_subproc.run.call_args_list[0].kwargs['env']['FOXGLOVE_LAB_SECRET'], '')

class Same(unittest.TestCase):
    """labkit.same(): two halves' RGB_STATE must match in on/hue/sat/brt/effect."""

    def test_equal_halves_return_true(self):
        a = [{'on': True, 'hue': 0, 'sat': 100, 'brt': 80, 'effect': 0},
             {'on': True, 'hue': 0, 'sat': 100, 'brt': 80, 'effect': 0}]
        b = [{'on': True, 'hue': 0, 'sat': 100, 'brt': 80, 'effect': 0},
             {'on': True, 'hue': 0, 'sat': 100, 'brt': 80, 'effect': 0}]
        self.assertTrue(labkit.same(a, b))

    def test_different_hue_returns_false(self):
        a = [{'on': True, 'hue': 0, 'sat': 100, 'brt': 80, 'effect': 0},
             {'on': True, 'hue': 0, 'sat': 100, 'brt': 80, 'effect': 0}]
        b = [{'on': True, 'hue': 120, 'sat': 100, 'brt': 80, 'effect': 0},
             {'on': True, 'hue': 120, 'sat': 100, 'brt': 80, 'effect': 0}]
        self.assertFalse(labkit.same(a, b))


class HueIs(unittest.TestCase):
    """labkit.hue_is(): hue predicate with a tolerance."""

    def test_exact_hue_within_tolerance(self):
        pred = labkit.hue_is(120)  # green
        state = [{'on': True, 'hue': 120, 'sat': 100, 'brt': 80, 'effect': 0},
                 {'on': True, 'hue': 120, 'sat': 100, 'brt': 80, 'effect': 0}]
        self.assertTrue(pred(state))

    def test_off_led_is_false(self):
        pred = labkit.hue_is(0)
        state = [{'on': False, 'hue': 0, 'sat': 100, 'brt': 80, 'effect': 0},
                 {'on': True, 'hue': 0, 'sat': 100, 'brt': 80, 'effect': 0}]
        self.assertFalse(pred(state))


class MockRun(unittest.TestCase):
    """BLOCKED only when the plugin runs and never connected to the mock."""

    def setUp(self):
        tree = ast.parse((Path(__file__).resolve().parent / 'broadcast.py').read_text(encoding='utf-8'))
        node = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == 'waits_for_obs')
        ns = {}
        exec(compile(ast.Module(body=[node], type_ignores=[]), '<broadcast>', 'exec'), ns)  # noqa: S102
        self.waits = ns['waits_for_obs']

    def test_a_plugin_that_never_tried_waits_for_obs(self):
        self.assertTrue(self.waits(False, {'connected': 'false'}, 0))

    def test_anything_else_is_judged(self):
        self.assertFalse(self.waits(True, {'connected': 'true'}, 1))
        self.assertFalse(self.waits(False, {'connected': 'false'}, 1), 'connected, Identify or not')
        self.assertFalse(self.waits(False, {}, 0), 'no facts: the plugin did not run')

    def test_the_mock_counts_a_connection_that_never_identifies(self):
        mock = obs_mock.ObsMock('test')
        self.assertEqual(mock.connections, 0)
        mock.server = MagicMock()  # no real socket: one connection, then the server closes
        mock.server.accept.side_effect = [(MagicMock(), None), OSError('closed')]
        with patch.object(obs_mock.threading, 'Thread'):
            mock._accept()
        self.assertEqual((mock.connections, mock.log), (1, []))


if __name__ == '__main__':
    unittest.main()