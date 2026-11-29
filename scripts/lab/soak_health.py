"""The soak's judgement of the keyboard's health counts (#1542): a count that didn't change during
the run isn't the run's error; a count that did is.

The counts are since each half's boot. The soak reads them (`health.read`) near its start and at its
end. A log line is excused only if it is the connect's `keyboard health warning:` line, every row in
it is a count this file knows (crates/foxglove-link/src/health.rs writes them), each reads the same
in the line, at the start and at the end, both halves were read both times and neither restarted in
between. Everything else stays an error. A count too low to have a row is unknown, never 0.
"""
import re
import time
from dataclasses import dataclass, field


def _n(one, many):
    """health.rs `plural`: "1 request failed", "4 requests failed" (a count of 0 has no row)."""
    return rf'(?:1 {re.escape(one)}|(?:[2-9]|[1-9]\d+) {re.escape(many)})'


# health.rs `errno_words`: the named codes, else the bare number.
_ERRNO = '|'.join([re.escape(w) for w in (
    '-1 EPERM, not allowed', '-5 EIO, I/O error', '-11 EAGAIN, not ready yet', '-12 ENOMEM, no buffer free',
    '-16 EBUSY, busy', '-19 ENODEV, no device', '-22 EINVAL, not turned on', '-105 ENOBUFS, no buffer free',
    '-116 ETIMEDOUT, timed out', '-128 ENOTCONN, not connected')] + [r'-?\d+'])
_ART = _n('art push failed', 'art pushes failed')
# The left's reasons (`art_error_words`) and the right's (`right_art_words`).
_LEFT_WHY = ['no relay link to the right', 'too big', 'busy', 'data out of range', "the PC's data didn't match its CRC",
             'relay timeout or write failure', 'the right refused the art', 'the PC stopped sending', 'unknown error']
_RIGHT_WHY = ['bad CRC', 'bad art data', 'too big', 'refused']


def _why(words):
    return r' \((?:' + '|'.join(re.escape(w) for w in words) + r')\)'


_RELAY, _REPORTS, _LIGHTS = 'Relay to the right half', 'Reports to the PC', 'Right lights'
# (the row's item, the counter's name in data/health.toml, the whole detail)
_COUNTERS = [(item, name, re.compile(detail)) for item, name, detail in (
    ('Left screen', 'art_failed', _ART + _why(_LEFT_WHY)),
    # The left's pushes to the right and the right's own refusals share this item.
    ('Right screen', 'art_failed', _ART + _why(_LEFT_WHY + _RIGHT_WHY)),
    ('Left screen', 'snap_errors', _n('screen snapshot failed', 'screen snapshots failed')),
    ('Right screen', 'snap_errors', _n('screen snapshot failed', 'screen snapshots failed')),
    (_RELAY, 'relay_timeouts', _n('request timed out', 'requests timed out')),
    (_RELAY, 'relay_unsticks', 'the link was dropped ' + _n('time', 'times') + ' to free a stuck request'),
    (_RELAY, 'relay_refused', _n('request failed', 'requests failed')),
    ("Right half's relay", 'relay_refused', _n('op refused', 'ops refused')),
    (_REPORTS, 'hid_reply_drops', _n('reply dropped', 'replies dropped') + re.escape(' (the reply queue was full)')),
    (_REPORTS, 'hid_dropped',
     _n('report dropped', 'reports dropped') + re.escape(' (the USB queue was full, or USB reset)')),
    (_REPORTS, 'hid_failed',
     _n('report refused', 'reports refused') + r': \d+ by USB, \d+ by Bluetooth'
     rf"(?:; USB's last: (?:{_ERRNO}))?(?:; Bluetooth's last: (?:{_ERRNO}))?"),
    (_REPORTS, 'hid_failed', _n('report refused by USB or Bluetooth', 'reports refused by USB or Bluetooth')),
    (_LIGHTS, 'light_sync_fails', _n('update to the right half failed', 'updates to the right half failed')),
    (_LIGHTS, 'rgb_mismatches', 'showed another colour than the left sent ' + _n('time', 'times')),
    ('Link between the halves', 'split_drops', r'(?:Left|Right) half saw it drop ' + _n('time', 'times')),
)]
# The subsystems of health.rs's count rows: a warning or failure there that isn't a known count
# (a stuck relay, a half not read, new wording) is never passed over.
_COUNT_SUBSYSTEMS = {'screens', 'relay', 'raw_hid', 'lighting', 'split'}
_FIRMWARE = re.compile(r'firmware \d+\.\d+\.\d+(?: \(dev\))? [^,]*, up (?P<up>[^,]+), last reset: .+')
# health.rs `duration_words`: (pattern, seconds per number, the step the words are cut to)
_UPTIME = [(re.compile(r'(\d+) d (\d+) h'), (86400, 3600), 3600), (re.compile(r'(\d+) h (\d+) min'), (3600, 60), 60),
           (re.compile(r'(\d+) min'), (60,), 60), (re.compile(r'(\d+) s'), (1,), 1)]
# The app's log line for a connect whose worst row is a warning (app/src/foxglove/health.rs
# `log_line`, kh::summary). A "failed" summary, or the failed-set line, is never excused.
_LINE = re.compile(r'\d{4}-\d\d-\d\d \d\d:\d\d:\d\dZ Foxglove: on connect, keyboard health warning: (?P<rows>.+) \[warning\]')
# How far the keyboard's clock and the PC's may disagree over one run before it counts as a restart.
_CLOCK_SLACK_S = 30
HALVES = ('Left', 'Right')


def counter_of(item, detail):
    """The count's key (item, counter, and for split drops the half that saw them), or None for any
    text that isn't exactly one of health.rs's count rows."""
    for it, name, pattern in _COUNTERS:
        if it == item and pattern.fullmatch(detail):
            return (item, name, detail.split(' ', 1)[0] + ' half' if name == 'split_drops' else '')
    return None


def uptime(words):
    """(seconds, step) from health.rs's uptime words, or None."""
    for pattern, units, step in _UPTIME:
        m = pattern.fullmatch(words)
        if m:
            return sum(int(n) * u for n, u in zip(m.groups(), units)), step
    return None


@dataclass
class Reading:
    """One `health.read`: each count row's words by key, each read half's uptime, the halves not
    read (`missing`), the rows not understood (`unknown`), and when the call began and ended."""
    counts: dict = field(default_factory=dict)
    up: dict = field(default_factory=dict)
    missing: list = field(default_factory=list)
    unknown: list = field(default_factory=list)
    began: float = 0.0
    done: float = 0.0
    rows: list = field(default_factory=list)

    def complete(self):
        return not self.missing and all(h in self.up for h in HALVES)


def reading(rows, began, done):
    """A Reading of `health.read`'s rows."""
    r = Reading(began=began, done=done, rows=rows)
    for row in rows:
        subsystem, item, level, detail = (row[k] for k in ('subsystem', 'item', 'level', 'detail'))
        if subsystem == 'firmware' and level == 'ok' and item in ('Left half', 'Right half'):
            m = _FIRMWARE.fullmatch(detail)
            up = m and uptime(m['up'])
            if up:
                r.up[item.split()[0]] = up
        elif subsystem in _COUNT_SUBSYSTEMS and level != 'ok':
            key = counter_of(item, detail)
            if key:
                r.counts.setdefault(key, []).append(detail)
            else:
                r.unknown.append(f'{item}: {detail} [{level}]')
    r.missing = [f"the {h.lower()} half's health wasn't read" for h in HALVES if h not in r.up]
    return r


def take(api, clock=time.monotonic):
    """Reads the keyboard's health now through the test app. Never raises for an app or API error:
    the Reading says why it has nothing."""
    began = clock()
    why = 'no connected device'
    try:
        for d in api.call('devices.list', {})['devices']:
            if not d.get('connected'):
                continue
            try:
                rows = api.call('health.read', {'device': d['id']})['rows']
            except RuntimeError as e:  # not the keyboard with the host link, or the app is gone
                why = str(e)
                continue
            return reading(rows, began, clock())
    except (RuntimeError, OSError, KeyError, TypeError, ValueError) as e:
        why = str(e)
    return Reading(missing=[f'health not read: {why}'], began=began, done=clock())


def restarted(start, end):
    """The halves whose uptime at the end is too short for them to have run since the start."""
    least = max(0.0, end.began - start.done - _CLOCK_SLACK_S)
    return [h for h in HALVES if h in start.up and h in end.up and sum(end.up[h]) <= start.up[h][0] + least]


def _name(key):
    item, counter, half = key
    return f'{item}: {counter}' + (f' ({half})' if half else '')


def _words(values):
    return ' and '.join(f"'{v}'" for v in values) if values else 'no row'


def compare(start, end):
    """The counts over the whole run: (status, reasons) with status 'PASS', 'FAIL' (a count changed,
    a half restarted, or a row isn't understood) or 'BLOCKED' (nothing seen to change, but a half
    wasn't read, so nothing is known about it)."""
    failed = [f'the {h.lower()} half restarted during the run: its counts since then say nothing about the run'
              for h in restarted(start, end)]
    failed += [f'{when}, not a count this check knows: {row}'
               for when, r in (('start', start), ('end', end)) for row in r.unknown]
    both = start.complete() and end.complete()
    for key in sorted(set(start.counts) | set(end.counts)):
        was, now = start.counts.get(key), end.counts.get(key)
        # With a half unread, a row on one side only is unknown, not a change.
        if was != now and (both or (was and now)):
            failed.append(f'{_name(key)} changed during the run: start {_words(was)}, end {_words(now)}')
    unread = [f'{when}: {m}' for when, r in (('start', start), ('end', end)) for m in r.missing]
    if failed:
        return 'FAIL', failed + unread
    return ('PASS', []) if both else ('BLOCKED', unread or ['a half was not read'])


def excuse(line, start, end):
    """(True, []) if `line` is a health warning whose every count stayed the same over the run, else
    (False, reasons); no reasons for a line that isn't such a warning."""
    m = _LINE.fullmatch(line)
    if not m:
        return False, []
    counts, why = {}, []
    for text in m['rows'].split(' [warning]; '):
        item, _, detail = text.partition(': ')
        key = counter_of(item, detail)
        if key:
            counts.setdefault(key, []).append(detail)
        else:
            why.append(f'not a count this check knows: {text}')
    why += [f'{when}: {m}' for when, r in (('start', start), ('end', end)) for m in r.missing]
    why += [f'the {h.lower()} half restarted during the run' for h in restarted(start, end)]
    if start.complete() and end.complete():
        for key, said in counts.items():
            was, now = start.counts.get(key), end.counts.get(key)
            if not said == was == now:
                why.append(f'{_name(key)} is not the same all run: line {_words(said)}, start {_words(was)}, '
                           f'end {_words(now)}')
    elif not why:
        why.append('a half was not read')
    return not why, why


def split_errors(lines, error, allowed, start, end):
    """The log's lines matching `error` and none of `allowed`, as (errors, excused): `errors` is
    [(line, reasons)], `excused` the health warnings whose counts didn't change."""
    errors, excused = [], []
    for line in lines:
        if not error.search(line) or any(a.search(line) for a in allowed):
            continue
        ok, why = excuse(line, start, end)
        if ok:
            excused.append(line)
        else:
            errors.append((line, why))
    return errors, excused
