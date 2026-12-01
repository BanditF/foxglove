"""The soak's health-count judgement (#1542, scripts/lab/soak_health.py): only counts that didn't
change during the run, and the one split drop per half of the soak's own re-link, are ignored. Also
soak.py run through over a fake labkit. A fake API and made-up rows: no app, keyboard or window."""

import contextlib
import io
import json
import re
import runpy
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / 'scripts' / 'lab'))

import soak_health as h  # noqa: E402

ERROR = re.compile(r"panick|\berror\b|\bfailed\b|can't|cannot", re.I)  # soak.py's
RELAY, REPORTS, SPLIT = 'Relay to the right half', 'Reports to the PC', 'Link between the halves'


def row(subsystem, item, detail, level='warn'):
    return {'subsystem': subsystem, 'item': item, 'level': level, 'detail': detail}


def half(side, up='2 h 4 min'):
    return row('firmware', f'{side} half', f'firmware 0.1.0 (dev) c068bcc, up {up}, last reset: power on', 'ok')


def counts(failed=7, left=5, right=4):
    """The rows of the line #1542 reports."""
    return [row('relay', RELAY, '3 requests timed out'),
            row('relay', RELAY, 'the link was dropped 1 time to free a stuck request'),
            row('relay', RELAY, f'{failed} requests failed'),
            row('raw_hid', REPORTS, '6 replies dropped (the reply queue was full)'),
            row('split', SPLIT, f'Left half saw it drop {left} times'),
            row('split', SPLIT, f'Right half saw it drop {right} times')]


def start(rows=None, up='2 h 4 min'):
    return h.reading([half('Left', up), half('Right', up)] + (counts() if rows is None else rows), 100, 101)


def end(rows=None, up='2 h 34 min'):
    return h.reading([half('Left', up), half('Right', up)] + (counts() if rows is None else rows), 1900, 1901)


def line(rows=None, worst='warning', level='warning'):
    body = '; '.join(f"{r['item']}: {r['detail']} [{level}]" for r in (counts() if rows is None else rows))
    return f'2026-11-28 10:00:00Z Foxglove: on connect, keyboard health {worst}: {body}'


class Counter(unittest.TestCase):

    def test_every_count_row_health_rs_writes_is_known(self):
        known = [
            ('Left screen', '1 art push failed (busy)'),
            ('Right screen', "2 art pushes failed (the PC's data didn't match its CRC)"),
            ('Right screen', '1 art push failed (bad CRC)'),
            ('Left screen', '1 screen snapshot failed'), ('Right screen', '3 screen snapshots failed'),
            (RELAY, '1 request timed out'), (RELAY, 'the link was dropped 12 times to free a stuck request'),
            (RELAY, '1 request failed'), ("Right half's relay", '5 ops refused'),
            (REPORTS, '1 reply dropped (the reply queue was full)'),
            (REPORTS, '2 reports dropped (the USB queue was full, or USB reset)'),
            (REPORTS, '3 reports refused: 1 by USB, 2 by Bluetooth'),
            (REPORTS, "3 reports refused: 1 by USB, 2 by Bluetooth; USB's last: -5 EIO, I/O error; "
                      "Bluetooth's last: -71"),
            (REPORTS, '1 report refused by USB or Bluetooth'),
            ('Right lights', '3 updates to the right half failed'),
            ('Right lights', 'showed another colour than the left sent 1 time'),
            (SPLIT, 'Left half saw it drop 3 times'),
        ]
        for item, detail in known:
            self.assertIsNotNone(h.counter_of(item, detail), detail)

    def test_anything_else_is_not_a_count(self):
        for item, detail in [
                (RELAY, '0 requests failed'), (RELAY, '1 requests failed'), (RELAY, '2 request failed'),
                (RELAY, '7 requests failed, and the app crashed'), (RELAY, 'error: 7 requests failed'),
                (RELAY, 'stuck: both request slots are held by unanswered requests'),
                (REPORTS, '7 requests failed'), ('Left screen', '1 art push failed (bad CRC)'),
                (REPORTS, "3 reports refused: 1 by USB, 2 by Bluetooth; USB's last: panicked"),
                ('Right half', "couldn't read its health: no relay link to the right half")]:
            self.assertIsNone(h.counter_of(item, detail), detail)

    def test_the_words_are_still_health_rs_words(self):
        source = (ROOT / 'crates' / 'foxglove-link' / 'src' / 'health.rs').read_text(encoding='utf-8')
        for words in ['art push failed', 'art pushes failed', 'screen snapshots failed', 'requests timed out',
                      'the link was dropped {} to free a stuck request', 'requests failed', 'ops refused',
                      '(the reply queue was full)', '(the USB queue was full, or USB reset)',
                      '{}: {} by USB, {} by Bluetooth', "{by}'s last: {}", 'reports refused by USB or Bluetooth',
                      'updates to the right half failed', 'showed another colour than the left sent {}',
                      '{side} half saw it drop {}', 'keyboard health {}: {}', '{} [{}]',
                      'firmware {} {}, up {}, last reset: {}', '{d} d {h} h', '{h} h {m} min']:
            self.assertIn(words, source)
        app = (ROOT / 'app' / 'src' / 'foxglove' / 'health.rs').read_text(encoding='utf-8')
        self.assertIn('Foxglove: on connect, {}', app)

    def test_uptime_words(self):
        self.assertEqual(h.uptime('45 s'), (45, 1))
        self.assertEqual(h.uptime('3 min'), (180, 60))
        self.assertEqual(h.uptime('2 h 4 min'), (7440, 60))
        self.assertEqual(h.uptime('1 d 2 h'), (93600, 3600))
        self.assertIsNone(h.uptime('a while'))


class Excuse(unittest.TestCase):

    def test_a_warning_with_unchanged_counts_is_ignored(self):
        self.assertTrue(ERROR.search(line()))
        self.assertEqual(h.excuse(line(), start(), end()), (True, []))
        self.assertEqual(h.compare(start(), end()), ('PASS', []))

    def test_one_grown_count_fails_the_line_and_is_named(self):
        ok, why = h.excuse(line(), start(), end(counts(failed=8)))
        self.assertFalse(ok)
        self.assertEqual(len(why), 1, why)
        self.assertIn('relay_refused', why[0])
        self.assertIn('8 requests failed', why[0])
        status, why = h.compare(start(), end(counts(failed=8)))
        self.assertEqual((status, len(why)), ('FAIL', 1))
        self.assertIn('relay_refused', why[0])

    def test_one_half_s_split_drops_are_named(self):
        _, why = h.excuse(line(), start(), end(counts(right=5)))
        self.assertEqual(len(why), 1, why)
        self.assertIn('split_drops (Right half)', why[0])

    def test_growth_before_the_start_reading_counts_too(self):
        ok, why = h.excuse(line(counts(failed=6)), start(), end())
        self.assertFalse(ok)
        self.assertIn('relay_refused', why[0])

    def test_a_count_that_went_down_hides_nothing(self):
        status, why = h.compare(start(), end(counts(failed=5)))
        self.assertEqual(status, 'FAIL')
        self.assertIn('relay_refused', why[0])
        status, _ = h.compare(start(), end([]))
        self.assertEqual(status, 'FAIL')
        self.assertFalse(h.excuse(line(), start(), end([]))[0])

    def test_a_new_count_fails(self):
        new = counts() + [row('lighting', 'Right lights', '3 updates to the right half failed')]
        status, why = h.compare(start(), end(new))
        self.assertEqual(status, 'FAIL')
        self.assertIn('light_sync_fails', why[0])
        self.assertIn('start no row', why[0])

    def test_a_restart_ignores_nothing_even_with_equal_counts(self):
        again = end(up='20 min')
        ok, why = h.excuse(line(), start(), again)
        self.assertFalse(ok)
        self.assertIn('restarted', why[0])
        status, why = h.compare(start(), again)
        self.assertEqual(status, 'FAIL')
        self.assertEqual(len(why), 2, why)  # both halves

    def test_a_young_keyboard_s_restart_is_seen(self):
        self.assertEqual(h.restarted(start(up='3 min'), end(up='33 min')), [])
        self.assertEqual(h.restarted(start(up='3 min'), end(up='25 min')), ['Left', 'Right'])
        self.assertEqual(h.restarted(start(up='1 d 2 h'), end(up='1 d 2 h')), [])
        self.assertEqual(h.restarted(start(up='1 d 2 h'), end(up='5 min')), ['Left', 'Right'])

    def test_a_missing_start_reading_ignores_nothing_and_never_passes(self):
        none = h.Reading(missing=['health not read: gone'])
        ok, why = h.excuse(line(), none, end())
        self.assertFalse(ok)
        self.assertIn('gone', why[0])
        status, why = h.compare(none, end())
        self.assertEqual(status, 'BLOCKED', why)

    def test_a_half_not_read_is_not_zero(self):
        left = h.reading([half('Left')] + counts()[:5], 100, 101)
        self.assertFalse(left.complete())
        self.assertFalse(h.excuse(line(), left, end())[0])
        self.assertEqual(h.compare(left, end())[0], 'BLOCKED')
        # A change among what both readings did see still fails.
        self.assertEqual(h.compare(left, end(counts(failed=9)))[0], 'FAIL')

    def test_a_health_row_that_is_no_count_fails(self):
        stuck = row('relay', RELAY, 'stuck: both request slots are held by unanswered requests', 'fail')
        self.assertEqual(h.compare(start(), end(counts() + [stuck]))[0], 'FAIL')
        self.assertFalse(h.excuse(line(counts() + [stuck]), start(), end())[0])

    def test_text_that_does_not_parse_stays_an_error(self):
        good = line()
        for bad in [good + ' panicked', good.replace(' [warning]', '', 1), 'x ' + good,
                    good.replace('on connect, ', ''), line(worst='failed'), line(level='failed'),
                    '2026-11-28 10:00:00Z Foxglove: keyboard health failed: Relay to the right half: 7 requests failed',
                    '2026-11-28 10:00:00Z Foxglove: keyboard health: nothing failed now',
                    '2026-11-28 10:00:00Z Foxglove: health notice: Relay to the right half failed']:
            self.assertFalse(h.excuse(bad, start(), end())[0], bad)


class Lines(unittest.TestCase):

    def test_split_keeps_other_errors_and_honours_allow(self):
        lines = ['2026-11-28 10:00:00Z Foxglove: started', line(),
                 '2026-11-28 10:00:01Z Foxglove: error: no', '2026-11-28 10:00:02Z Foxglove: known failed thing']
        errors, excused = h.split_errors(lines, ERROR, [re.compile('known')], start(), end())
        self.assertEqual(errors, [(lines[2], [])])
        self.assertEqual(excused, [lines[1]])


RISE = h.relink_rise()


def split(left=None, right=None):
    return [row('split', SPLIT, f'{side} half saw it drop {n} times')
            for side, n in (('Left', left), ('Right', right)) if n is not None]


class Relink(unittest.TestCase):
    """The soak's own re-link: exactly one more split drop on each half."""

    def judged(self, was, now):
        return h.compare(start(was), end(now), RISE)

    def test_one_more_drop_on_each_half_passes_and_excuses_the_line(self):
        after = end(counts(left=6, right=5))
        self.assertEqual(h.compare(start(), after, RISE), ('PASS', []))
        self.assertEqual(h.excuse(line(), start(), after, RISE), (True, []))
        # A line written after the re-link reads the new count.
        self.assertTrue(h.excuse(line(counts(left=6, right=5)), start(), after, RISE)[0])
        errors, excused = h.split_errors([line()], ERROR, [], start(), after, RISE)
        self.assertEqual((errors, excused), ([], [line()]))
        # Without a re-link the same rise still fails.
        self.assertEqual(h.compare(start(), after)[0], 'FAIL')
        self.assertFalse(h.excuse(line(), start(), after)[0])

    def test_any_other_split_rise_fails(self):
        for left, right in [(7, 5), (6, 6), (5, 4), (6, 4), (5, 5), (4, 5)]:
            after = end(counts(left=left, right=right))
            self.assertEqual(h.compare(start(), after, RISE)[0], 'FAIL', (left, right))
            self.assertFalse(h.excuse(line(), start(), after, RISE)[0], (left, right))
        _, why = h.compare(start(), end(counts(left=6, right=6)), RISE)
        self.assertEqual(len(why), 1, why)
        self.assertIn('split_drops (Right half)', why[0])

    def test_a_line_with_some_other_split_count_is_an_error(self):
        after = end(counts(left=6, right=5))
        self.assertFalse(h.excuse(line(counts(left=4)), start(), after, RISE)[0])

    def test_the_line_is_never_ignored_for_the_re_link_alone(self):
        after = end(counts(failed=8, left=6, right=5))
        ok, why = h.excuse(line(), start(), after, RISE)
        self.assertFalse(ok)
        self.assertEqual(len(why), 1, why)
        self.assertIn('relay_refused', why[0])
        status, why = h.compare(start(), after, RISE)
        self.assertEqual((status, len(why)), ('FAIL', 1))
        new = counts(left=6, right=5) + [row('lighting', 'Right lights', '3 updates to the right half failed')]
        self.assertEqual(h.compare(start(), end(new), RISE)[0], 'FAIL')

    def test_below_the_warning_level_the_rise_is_not_seen(self):
        status, notes = self.judged([], [])
        self.assertEqual((status, len(notes)), ('PASS', 2), notes)
        self.assertIn("can't be seen", notes[0])
        # From 2 or fewer, 3 may or may not be exactly 1 more; 4 is more.
        self.assertEqual(self.judged([], split(3, 3))[0], 'BLOCKED')
        self.assertEqual(self.judged([], split(left=3))[0], 'BLOCKED')
        self.assertEqual(self.judged([], split(left=4))[0], 'FAIL')
        self.assertEqual(self.judged(split(left=3), [])[0], 'FAIL')

    def test_a_half_not_read_blocks_and_a_seen_wrong_rise_still_fails(self):
        left = h.reading([half('Left')] + split(left=5), 100, 101)
        self.assertEqual(h.compare(left, end(split(6, 4)), RISE)[0], 'BLOCKED')
        self.assertEqual(h.compare(left, end(split(7, 4)), RISE)[0], 'FAIL')

    def test_a_restart_is_still_seen(self):
        self.assertEqual(h.compare(start(), end(counts(left=6, right=5), up='20 min'), RISE)[0], 'FAIL')

    def test_the_warning_level_is_health_toml_s(self):
        table = (ROOT / 'crates' / 'foxglove-link' / 'data' / 'health.toml').read_text(encoding='utf-8')
        self.assertEqual(int(re.search(r'^split_drops = (\d+),', table, re.M)[1]), h.SPLIT_WARN)


class Around(unittest.TestCase):
    """The expected drop must be the re-link's: between the reads just before and after it."""

    def judged(self, was, before, after, now):
        read = lambda rows: end(rows) if isinstance(rows, list) else rows
        return h.compare(start(was), end(now), RISE, (read(before), read(after)))

    def test_a_drop_at_the_re_link_passes(self):
        old, new = split(5, 4), split(6, 5)
        self.assertEqual(self.judged(old, old, new, new), ('PASS', []))

    def test_a_drop_that_came_before_or_after_the_re_link_fails(self):
        old, new = split(5, 4), split(6, 5)
        # The re-link's own drop not counted, and one unrelated drop later: +1 over the run.
        status, why = self.judged(old, old, old, new)
        self.assertEqual((status, len(why)), ('FAIL', 2), why)
        self.assertIn('during the re-link', why[0])
        status, why = self.judged(old, new, new, new)
        self.assertEqual((status, len(why)), ('FAIL', 2), why)
        # Rows missing at the re-link don't hide a change seen on one side of it.
        status, why = self.judged(old, new, h.Reading(missing=['gone']), new)
        self.assertEqual(status, 'FAIL')
        self.assertIn('changed before the re-link', why[0])
        status, why = self.judged(old, h.Reading(missing=['gone']), old, new)
        self.assertEqual(status, 'FAIL')
        self.assertIn('changed after the re-link', why[0])
        # A row that appears before the re-link is a rise outside it.
        self.assertEqual(self.judged([], split(3, 3), split(4, 4), split(4, 4))[0], 'FAIL')

    def test_without_rows_at_the_re_link_the_run_is_judged_start_to_end(self):
        old, new = split(5, 4), split(6, 5)
        gone = h.Reading(missing=['health not read: gone'])
        status, notes = self.judged(old, gone, gone, new)
        self.assertEqual((status, len(notes)), ('PASS', 2), notes)
        self.assertIn('start to the end only', notes[0])
        self.assertEqual(self.judged(old, gone, gone, old)[0], 'FAIL')
        status, notes = self.judged([], [], [], [])
        self.assertEqual((status, len(notes)), ('PASS', 2), notes)
        self.assertIn("can't be seen", notes[0])
        self.assertEqual(self.judged([], [], split(3, 3), split(3, 3))[0], 'BLOCKED')


class RelayFailed(unittest.TestCase):
    """The left may count one failed relay request at the re-link, and nothing else may change."""

    def judged(self, was, before, after, now):
        """compare's status and reasons, and whether a connect's line (the start's counts, or the end's
        where the start has no relay row) is excused, for four readings: a left count (None: no row), or a Reading as it is. The split
        drops rise as the re-link's own."""
        def read(v, drops, make=end):
            if isinstance(v, h.Reading):
                return v
            said = '1 request failed' if v == 1 else f'{v} requests failed'
            return make(([] if v is None else [row('relay', RELAY, said)]) + drops)

        old, new = split(5, 4), split(6, 5)
        first, last = read(was, old, start), read(now, new)
        relink = (read(before, old), read(after, new))
        status, why = h.compare(first, last, RISE, relink)
        logged = first if h._LEFT_FAILED in first.counts else last  # a line that has the relay's row, if any
        return status, why, h.excuse(line(logged.rows[2:]), first, last, RISE, relink)[0]

    def passes(self, *four):
        self.assertEqual(self.judged(*four), ('PASS', [], True), four)

    def fails(self, *four):
        status, why, excused = self.judged(*four)
        self.assertEqual((status, excused), ('FAIL', False), (four, why))
        self.assertTrue(all('relay_refused' in w for w in why), why)

    def test_no_rise_or_one_at_the_re_link_passes(self):
        self.passes(12, 12, 12, 12)
        self.passes(12, 12, 13, 13)

    def test_a_line_may_read_either_side_of_the_rise_only(self):
        first, last = start(counts()), end(counts(failed=8, left=6, right=5))
        around = (first, last)
        for failed, ok in [(7, True), (8, True), (6, False), (9, False)]:
            got = h.excuse(line(counts(failed=failed)), first, last, RISE, around)
            self.assertEqual(got[0], ok, (failed, got))
        errors, excused = h.split_errors([line()], ERROR, [], first, last, RISE, around)
        self.assertEqual((errors, excused), ([], [line()]))
        # Not without the reads around the re-link, nor without a re-link that happened.
        self.assertFalse(h.excuse(line(), first, last, RISE)[0])
        self.assertFalse(h.excuse(line(), first, last, None, around)[0])
        self.assertEqual(h.compare(first, last, None, around)[0], 'FAIL')

    def test_any_other_count_in_the_line_still_counts(self):
        first, last = start(counts()), end(counts(failed=8, left=6, right=5))
        more = counts() + [row('lighting', 'Right lights', '3 updates to the right half failed')]
        ok, why = h.excuse(line(more), first, last, RISE, (first, last))
        self.assertFalse(ok)
        self.assertEqual(len(why), 1, why)
        self.assertIn('light_sync_fails', why[0])

    def test_a_rise_of_two_or_a_fall_at_the_re_link_fails(self):
        self.fails(12, 12, 14, 14)
        self.fails(12, 12, 11, 11)
        self.fails(12, 12, None, None)

    def test_a_change_outside_the_re_link_fails(self):
        self.fails(12, 13, 13, 13)
        self.fails(12, 12, 12, 13)
        self.fails(12, 12, 13, 14)
        self.fails(12, 13, 14, 14)
        self.fails(None, 5, 5, 5)

    def test_the_right_half_s_refused_count_may_not_change(self):
        def read(n, make=end):
            return make(counts() + [row('relay', "Right half's relay", f'{n} ops refused')])

        for values in [(6, 6, 7, 7), (6, 7, 7, 7), (6, 6, 6, 7)]:
            first = read(values[0], start)
            before, after, last = (read(n) for n in values[1:])
            # These rows' split drops don't rise, so only the relay's allowance is asked for.
            status, why = h.compare(first, last, {h._LEFT_FAILED: 1}, (before, after))
            self.assertEqual((status, len(why)), ('FAIL', 1), (values, why))
            self.assertIn("Right half's relay", why[0])
            ok, why = h.excuse(line(first.rows[2:]), first, last, {h._LEFT_FAILED: 1}, (before, after))
            self.assertFalse(ok)
            self.assertEqual(len(why), 1, why)
            self.assertIn("Right half's relay", why[0])

    def test_no_row_is_a_count_below_the_warning_level(self):
        for four in [(None, None, None, None), (None, None, 1, 1)]:  # at most 1, whatever it was
            self.assertEqual(self.judged(*four)[:2], ('PASS', []), four)
        # From as few as 0 or as many as 4, a first row of 5 may or may not be 1 more; 6 is more.
        status, why, _ = self.judged(None, None, 5, 5)
        self.assertEqual((status, len(why)), ('BLOCKED', 1), why)
        self.assertIn("can't be shown", why[0])
        self.fails(None, None, 6, 6)

    def test_a_reading_not_taken_is_not_zero(self):
        gone = h.Reading(missing=['health not read: gone'])
        for around in [(gone, 13), (12, gone), (gone, gone)]:
            status, why, excused = self.judged(12, *around, 13)
            self.assertEqual((status, excused), ('BLOCKED', False), (around, why))
            self.assertIn("can't be placed", why[0])
        status, why, excused = self.judged(12, gone, gone, 12)  # unchanged; only the split drops are noted
        self.assertEqual((status, excused), ('PASS', True), why)
        self.assertFalse([w for w in why if 'relay_refused' in w])
        self.fails(12, gone, gone, 14)
        self.fails(12, 13, gone, 13)
        self.fails(12, gone, 12, 13)
        # A read of the right half alone says nothing about the left's count.
        right = h.reading([half('Right')] + split(right=4), 1900, 1901)
        status, why, excused = self.judged(12, right, 13, 13)
        self.assertEqual((status, excused), ('BLOCKED', False), why)
        # Nor does an end that wasn't read: blocked, not a fall to nothing.
        self.assertEqual(self.judged(12, 12, 13, gone)[0], 'BLOCKED')

    def test_the_warning_level_is_health_toml_s(self):
        table = (ROOT / 'crates' / 'foxglove-link' / 'data' / 'health.toml').read_text(encoding='utf-8')
        self.assertEqual(int(re.search(r'^relay_refused = (\d+),', table, re.M)[1]), h.RELAY_WARN)


class Soak(unittest.TestCase):
    """soak.py from its start to its verdict, over a fake labkit and foxglove-lab: nothing is launched,
    read from a keyboard or waited for."""

    COUNTS = "end: no health count changed during the soak, the re-link's own rises apart"

    def soak(self, *reads, log='2026-11-28 10:00:00Z Foxglove: started\n'):
        tmp = tempfile.TemporaryDirectory(prefix='soak-test-')
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        cfg = root / 'cfg'
        (cfg / 'logs').mkdir(parents=True)
        (cfg / 'logs' / 'foxglove.log').write_text(log, encoding='utf-8')
        healths = [[half('Left'), half('Right')] + rows for rows in reads]
        results, redraw, restored = {}, [], []

        class Checks:
            results = []

            def __call__(self, name, ok, detail='', blocked=False):
                results[name] = (bool(ok), detail)

            def finish(self):
                results['finished'] = True

        def call(method, params):
            if method == 'devices.list':
                return {'devices': [{'id': 'kb', 'connected': True}]}
            if method == 'health.read':
                return {'rows': healths.pop(0)}
            return {'rect': [0, 0, 1, 1], 'iconic': False, 'on_screen': True}

        def log_lines(config, text):
            if text != '(display change)':
                return [text]
            restored.append(text)
            return [] if len(restored) == 1 else ['(display change) restored to 0,0']

        def run(command, **kw):
            if command[2] == 'status':
                redraw.append(1)
                return types.SimpleNamespace(stdout=f'RIGHT_REDRAWS: {len(redraw)}\n')
            folder = Path(command[command.index('--out') + 1])
            folder.mkdir(parents=True)
            name = 'right-redraw-after-wake' if folder.name == 'idle-wake' else folder.name
            case = {'name': name, 'status': 'PASS', 'steps': [{'actual': 'ok'}]}
            (folder / 'report.json').write_text(json.dumps({'cases': [case]}), encoding='utf-8')
            return types.SimpleNamespace(stdout='')

        fake = types.ModuleType('labkit')
        app = mock.MagicMock()
        app.__enter__.return_value = app
        app.__exit__.return_value = False
        app.proc.poll.return_value = None
        app.env = {}
        fake.__dict__.update(
            App=lambda *a, **kw: app, tool_arg=lambda name: str, Checks=Checks, REPO=root, TARGET=root,
            Windows=mock.MagicMock(), connect=lambda *a, **kw: mock.Mock(call=call), log_lines=log_lines,
            require_app_ok=lambda: None, require_real_keyboard=lambda: None, require_real_windows=lambda: None,
            require_user_idle=lambda s: None, temp_config=lambda prefix: cfg, remove_temp_folders=lambda: None,
            wait=lambda read, done, seconds, poll=1: (lambda v: (bool(done(v)), v))(read()))
        with mock.patch.dict(sys.modules, {'labkit': fake}), mock.patch('subprocess.run', run), \
                mock.patch('time.sleep'), mock.patch('threading.Timer'), \
                mock.patch.object(sys, 'argv', ['soak.py', '--app', 'no-app']), \
                contextlib.redirect_stdout(io.StringIO()):
            runpy.run_path(str(ROOT / 'scripts' / 'lab' / 'soak.py'), run_name='__main__')
        self.assertEqual(healths, [])
        summary = next(root.glob('lab-reports/*/summary.json'))
        return results, json.loads(summary.read_text(encoding='utf-8'))

    def test_a_normal_run_reaches_its_verdict_and_reports_the_relay(self):
        old, new = counts(), counts(failed=9, left=6, right=5)
        results, summary = self.soak(old, old, new, new)
        self.assertTrue(results.pop('finished'))
        failed = {name: detail for name, (ok, detail) in results.items() if not ok}
        self.assertEqual(list(failed), [self.COUNTS], failed)  # a rise of 2, more than the re-link's
        self.assertEqual(len(summary['relay_failed']), 2)
        self.assertIn('during the re-link: rose', summary['relay_failed'][0])

    def test_one_relay_failure_at_the_re_link_passes_the_line_and_the_counts(self):
        old, new = counts(), counts(failed=8, left=6, right=5)
        logged = line() + '\n'
        results, _ = self.soak(old, old, new, new, log=logged)
        self.assertTrue(results.pop('finished'))
        self.assertTrue(all(ok for ok, _ in results.values()), results)
        # The same rise after the re-link fails both.
        late = counts(left=6, right=5)
        results, _ = self.soak(old, old, late, new, log=logged)
        self.assertTrue(results.pop('finished'))
        self.assertEqual(sorted(name for name, (ok, _) in results.items() if not ok),
                         sorted([self.COUNTS, 'end: no error lines in foxglove.log']))

    def test_the_count_check_is_told_when_the_drop_happened(self):
        old, new = counts(), counts(left=6, right=5)
        results, _ = self.soak(old, old, new, new)
        self.assertTrue(results.pop('finished'))
        self.assertTrue(all(ok for ok, _ in results.values()), results)
        results, _ = self.soak(old, old, old, new)
        ok, detail = results[self.COUNTS]
        self.assertFalse(ok)
        self.assertIn('during the re-link', detail[0])


class RelayTimeline(unittest.TestCase):

    def told(self, before, after):
        return h.relay_timeline([('at the start', start()), ('before the re-link', before),
                                 ('after the re-link', after), ('at the end', end())])

    def test_a_rise_during_the_re_link_is_reported(self):
        left, right = self.told(start(), end(counts(failed=9)))
        self.assertIn(f'{RELAY}: relay_refused during the re-link: rose (', left)
        for words in ["before the re-link '7 requests failed'", "after the re-link '9 requests failed'",
                      "at the end '7 requests failed'"]:
            self.assertIn(words, left)
        self.assertIn("Right half's relay: relay_refused during the re-link: not visible", right)

    def test_the_other_answers(self):
        self.assertIn('did not rise', self.told(start(), end())[0])
        self.assertIn('went down', self.told(start(), end(counts(failed=6)))[0])
        self.assertIn(': rose', self.told(start([]), end())[0])
        gone = self.told(start(), h.Reading(missing=['health not read: gone']))[0]
        self.assertIn('not known', gone)
        self.assertIn('after the re-link not read', gone)


class FakeApi:
    def __init__(self, devices, rows):
        self.devices, self.rows = devices, rows

    def call(self, method, params):
        if method == 'devices.list':
            return {'devices': self.devices}
        got = self.rows[params['device']]
        if isinstance(got, Exception):
            raise got
        return {'rows': got}


class Take(unittest.TestCase):

    def test_reads_the_keyboard_that_answers(self):
        api = FakeApi([{'id': 'lamp', 'connected': True}, {'id': 'kb', 'connected': True}],
                      {'lamp': RuntimeError('no keyboard'), 'kb': [half('Left'), half('Right')] + counts()})
        r = h.take(api, clock=lambda: 5.0)
        self.assertTrue(r.complete())
        self.assertEqual((r.began, r.done), (5.0, 5.0))
        self.assertEqual(sum(len(v) for v in r.counts.values()), 6)

    def test_every_failure_is_a_missing_reading(self):
        for api in [FakeApi([], {}), FakeApi([{'id': 'kb', 'connected': False}], {}),
                    FakeApi([{'id': 'kb', 'connected': True}], {'kb': RuntimeError('pipe closed')}),
                    FakeApi([{'id': 'kb', 'connected': True}], {'kb': OSError('broken')}),
                    FakeApi([{'id': 'kb', 'connected': True}], {'kb': [{'item': 'x'}]}),
                    FakeApi([{'id': 'kb', 'connected': True}], {'kb': []})]:
            r = h.take(api)
            self.assertFalse(r.complete())
            self.assertTrue(r.missing)


if __name__ == '__main__':
    unittest.main()
