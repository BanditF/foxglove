"""labkit's underglow colour checks: they pass only when the reading proves the plugin's lease. Nothing
here launches anything or touches hardware."""

import os
import sys
import unittest
from pathlib import Path
from unittest import mock

os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
sys.path.insert(0, str(Path(__file__).resolve().parent))

import labkit  # noqa: E402


def halves(left, right=None, brt=60):
    return [dict(on=True, hue=h, sat=80, brt=brt, effect=0) for h in (left, left if right is None else right)]


class Colour(unittest.TestCase):
    def said(self, original, now, taken=None, due=True):
        said = []

        def check(name, ok, detail, blocked=False):
            said.append('BLOCKED' if blocked else 'PASS' if ok else 'FAIL')

        clock = iter(range(1000))
        with mock.patch.object(labkit.time, 'time', lambda: next(clock)), mock.patch.object(labkit.time, 'sleep'):
            if taken is None:
                ok = labkit.leased_colour(check, 'red', lambda: now, original, 0, 3)
            else:
                ok = labkit.given_back(check, 'back', taken, lambda: now, original, 3, due)
        return ok, said

    def test_a_change_to_the_colour_passes(self):
        self.assertEqual(self.said(halves(120), halves(0)), (True, ['PASS']))

    def test_red_before_the_run_and_unchanged_is_blocked(self):
        self.assertEqual(self.said(halves(0), halves(0)), (False, ['BLOCKED']))
        self.assertEqual(self.said(halves(0, 120), halves(0)), (False, ['BLOCKED']))  # one half proves nothing

    def test_red_before_the_run_but_changed_passes(self):
        self.assertEqual(self.said(halves(0), halves(0, brt=100)), (True, ['PASS']))

    def test_another_colour_or_no_reading_fails(self):
        self.assertEqual(self.said(halves(120), halves(120)), (False, ['FAIL']))
        self.assertEqual(self.said(halves(0), []), (False, ['FAIL']))

    def test_no_reading_from_before_the_run_is_blocked(self):
        self.assertEqual(self.said([], halves(0)), (False, ['BLOCKED']))

    def test_lights_back_count_only_after_the_colour_was_seen(self):
        self.assertEqual(self.said(halves(120), halves(120), taken=True), (True, ['PASS']))
        self.assertEqual(self.said(halves(120), halves(0), taken=True), (False, ['FAIL']))
        self.assertEqual(self.said(halves(120), halves(120), taken=False), (False, ['BLOCKED']))

    def test_lights_that_differ_fail_though_the_colour_was_never_proven(self):
        self.assertEqual(self.said(halves(0, 120), halves(0), taken=False), (False, ['FAIL']))
        self.assertEqual(self.said(halves(120), halves(0, 120), taken=False), (False, ['FAIL']))

    def test_a_missing_reading_proves_nothing_about_an_unproven_colour(self):
        self.assertEqual(self.said(halves(120), [], taken=False), (False, ['BLOCKED']))
        self.assertEqual(self.said([], halves(0), taken=False), (False, ['BLOCKED']))
        self.assertEqual(self.said(halves(120), [], taken=True), (False, ['FAIL']))

    def test_lights_not_yet_due_back_are_blocked(self):
        self.assertEqual(self.said(halves(120), halves(0), taken=True, due=False), (False, ['BLOCKED']))


if __name__ == '__main__':
    unittest.main()
