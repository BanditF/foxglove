"""The soak's judgement of the keyboard's health counts (#1542): a count that didn't change during
the run isn't the run's error; a count that did is.

The counts are since each half's boot. The soak reads them (`health.read`) near its start and at its
end. A log line is excused only if it is the connect's `keyboard health warning:` line, every row in
it is a count this file knows (crates/foxglove-link/src/health.rs writes them), each reads the same
in the line, at the start and at the end, both halves were read both times and neither restarted in
between. Everything else stays an error. A count too low to have a row is unknown, never 0.

Only the soak's own re-link may raise counts. It drops the split link once, so each half's split_drops
(`relink_rise`) must read exactly 1 higher after it than before it, and stay unchanged for the rest of
the run (judged start to end only where there is no row on both sides of the re-link).

A request in flight while that link drops counts as failed, so the left's relay requests failed
(`relay_refused`) may also rise by 0 or 1, only between the reads just before and just after the
re-link (`_at_relink`). The right's refused count has no such allowance. `relay_timeline` says what
both did around the re-link; it only reports.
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
_SPLIT = 'Link between the halves'
# data/health.toml's split_drops warning level: a lower count has no row (a test keeps them equal).
SPLIT_WARN = 3
# data/health.toml's relay_refused warning level, likewise.
RELAY_WARN = 5
# The relay's failed requests, as the left and the right count them.
_RELAY_FAILED = ((_RELAY, 'relay_refused', ''), ("Right half's relay", 'relay_refused', ''))
# The one count the re-link may, but need not, raise.
_LEFT_FAILED = _RELAY_FAILED[0]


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


def relink_rise():
    """The rises one split re-link accounts for: each half saw the link drop exactly once more, and
    the left may have had one more relay request fail (at most that: `_at_relink`)."""
    return {**{(_SPLIT, 'split_drops', f'{h} half'): 1 for h in HALVES}, _LEFT_FAILED: 1}


def _count(values):
    """The number in a split_drops row, or None without exactly one such row."""
    m = re.search(r'saw it drop (\d+) times?$', values[0]) if values and len(values) == 1 else None
    return int(m[1]) if m else None


def _expected(key, was, now, step, both):
    """A count expected to rise by `step`: (status, words), status None when there is nothing to
    say."""
    seen = f'start {_words(was)}, end {_words(now)}'
    a, b = _count(was), _count(now)
    if a is not None and b is not None:
        if b == a + step:
            return None, ''
        return 'FAIL', f"{_name(key)} should have risen by exactly {step} (the soak's re-link): {seen}"
    if not both:
        return None, ''  # the unread half blocks the check
    if was:
        return 'FAIL', f'{_name(key)} changed during the run: {seen}'
    if b is None:
        return 'PASS', (f'{_name(key)}: no row at either reading (below {SPLIT_WARN}), so a rise of {step} '
                        "can't be seen")
    if b - (SPLIT_WARN - 1) > step:  # even from the highest count without a row
        return 'FAIL', f"{_name(key)} rose by more than the {step} of the soak's re-link: {seen}"
    return 'BLOCKED', (f'{_name(key)}: no row at the start (below {SPLIT_WARN}), so a rise of exactly {step} '
                       f"can't be shown: end {_words(now)}")


def _around(key, start, before, after, end, step):
    """An expected rise placed at the re-link, from the reads just `before` and `after` it: what is
    wrong, or None. Without a row on both sides the re-link itself says nothing."""
    was, now = before.counts.get(key), after.counts.get(key)
    a, b = _count(was), _count(now)
    if a is not None and b is not None and b != a + step:
        return (f"{_name(key)} should have risen by exactly {step} during the re-link: before it {_words(was)}, "
                f'after it {_words(now)}')
    for when, x, y in (('before', start, before), ('after', after, end)):
        p, q = x.counts.get(key), y.counts.get(key)
        if p != q and ((x.complete() and y.complete()) or (p and q)):
            return f'{_name(key)} changed {when} the re-link: {_words(p)}, then {_words(q)}'
    return None


def _span(was, now):
    """(least, most) a relay failure count grew between two read rows, no row being any count below
    RELAY_WARN; negative when it went down or a side isn't one count."""
    if was == now:
        return 0, 0
    a, b = (int(v[0].split()[0]) if v and len(v) == 1 else None for v in (was, now))
    if b is None:
        return -1, -1
    if not was:
        return max(0, b - (RELAY_WARN - 1)), b
    return (-1, -1) if a is None else (b - a, b - a)


def _at_relink(key, start, before, after, end, step):
    """A count that may rise by up to `step` from just `before` to just `after` the re-link and not
    otherwise: (status, words), status None when nothing is wrong. A reading without the row and with
    a half unread says nothing about the count: it is not 0."""
    def known(r):
        return key in r.counts or r.complete()

    def seen(x, y):
        return f'{_words(x.counts.get(key))}, then {_words(y.counts.get(key))}'

    for when, x, y in (('before', start, before), ('after', after, end)):
        if known(x) and known(y) and x.counts.get(key) != y.counts.get(key):
            return 'FAIL', f'{_name(key)} changed {when} the re-link: {seen(x, y)}'
    unsure = ''
    for when, x, y in (('during the re-link', before, after), ('from the start to the end', start, end)):
        if not (known(x) and known(y)):
            continue
        least, most = _span(x.counts.get(key), y.counts.get(key))
        if least < 0 or least > step:
            return 'FAIL', (f'{_name(key)} may only rise by up to {step}, at the re-link; {when}: '
                            f'{seen(x, y)}')
        if x is before and most > step:
            unsure = (f'{_name(key)}: no row before the re-link (below {RELAY_WARN}), so a rise of at most {step} '
                      f"can't be shown: after it {_words(y.counts.get(key))}")
    if (not unsure and known(start) and known(end) and start.counts.get(key) != end.counts.get(key)
            and not (known(before) and known(after))):
        unsure = (f"{_name(key)} changed, and without both reads around the re-link it can't be placed there: "
                  f'start to end {seen(start, end)}')
    return ('BLOCKED', unsure) if unsure else (None, '')


def compare(start, end, rise=None, relink=None):
    """The counts over the whole run: (status, reasons) with status 'PASS', 'FAIL' (a count changed
    other than by its expected `rise`, a half restarted, or a row isn't understood) or 'BLOCKED'
    (nothing seen to be wrong, but a half wasn't read or an expected rise can't be checked). `relink`
    is the readings (just before, just after) the re-link: an expected rise must then happen between
    them. A PASS may carry notes on expected rises too low to be seen, or not seen at the re-link.
    The left's relay failures get their rise only with `relink` (`_at_relink`)."""
    rise = rise or {}
    unsure, notes = [], []
    failed = [f'the {h.lower()} half restarted during the run: its counts since then say nothing about the run'
              for h in restarted(start, end)]
    failed += [f'{when}, not a count this check knows: {row}'
               for when, r in (('start', start), ('end', end)) for row in r.unknown]
    both = start.complete() and end.complete()
    for key in sorted(set(start.counts) | set(end.counts) | set(rise)):
        was, now = start.counts.get(key), end.counts.get(key)
        status = None
        if key == _LEFT_FAILED and key in rise and relink:
            status, words = _at_relink(key, start, *relink, end, rise[key])
        elif key != _LEFT_FAILED and key in rise:
            status, words = _expected(key, was, now, rise[key], both)
            if relink and status != 'FAIL':
                wrong = _around(key, start, *relink, end, rise[key])
                if wrong:
                    status, words = 'FAIL', wrong
                elif status is None and any(_count(r.counts.get(key)) is None for r in relink):
                    status, words = 'PASS', (f'{_name(key)}: judged from the start to the end only (no row '
                                             'both just before and just after the re-link)')
        # With a half unread, a row on one side only is unknown, not a change.
        elif was != now and (both or (was and now)):
            status, words = 'FAIL', f'{_name(key)} changed during the run: start {_words(was)}, end {_words(now)}'
        if status:
            {'FAIL': failed, 'BLOCKED': unsure, 'PASS': notes}[status].append(words)
    unread = [f'{when}: {m}' for when, r in (('start', start), ('end', end)) for m in r.missing]
    if failed:
        return 'FAIL', failed + unsure + unread
    if unsure or not both:
        return 'BLOCKED', unsure + unread or ['a half was not read']
    return 'PASS', notes


def excuse(line, start, end, rise=None, relink=None):
    """(True, []) if `line` is a health warning whose every count stayed the same over the run (one
    with an expected `rise`: grew by exactly that, the line reading either side of it; the left's
    relay failures: as `_at_relink` allows with the `relink` reads, the line likewise), else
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
            step = (rise or {}).get(key)
            if step and key == _LEFT_FAILED:
                allowed = relink and _at_relink(key, start, *relink, end, step)[0] is None
                same = said in (was, now) if allowed else said == was == now
            elif step:
                a, b = _count(was), _count(now)
                same = a is not None and b == a + step and said in (was, now)
            else:
                same = said == was == now
            if not same:
                why.append(f'{_name(key)} is not the same all run: line {_words(said)}, start {_words(was)}, '
                           f'end {_words(now)}')
    elif not why:
        why.append('a half was not read')
    return not why, why


def split_errors(lines, error, allowed, start, end, rise=None, relink=None):
    """The log's lines matching `error` and none of `allowed`, as (errors, excused): `errors` is
    [(line, reasons)], `excused` the health warnings whose counts didn't change, expected rises
    apart."""
    errors, excused = [], []
    for line in lines:
        if not error.search(line) or any(a.search(line) for a in allowed):
            continue
        ok, why = excuse(line, start, end, rise, relink)
        if ok:
            excused.append(line)
        else:
            errors.append((line, why))
    return errors, excused


def _during(key, before, after):
    """Whether one count rose between two readings."""
    was, now = before.counts.get(key), after.counts.get(key)
    if was and now:
        a, b = (int(re.search(r'\d+', v[0])[0]) for v in (was, now))
        return 'rose' if b > a else 'went down' if b < a else 'did not rise'
    if not (before.complete() and after.complete()):
        return 'not known: a half was not read'
    if now:
        return 'rose'
    return 'went down' if was else 'not visible: no row (below its warning level) before or after'


def relay_timeline(readings):
    """The relay's failed requests around the re-link, one line per counting side. `readings` is
    [(when, Reading)] in time order and holds 'before the re-link' and 'after the re-link'. A
    report only: `compare` judges the rises."""
    by = dict(readings)
    out = []
    for key in _RELAY_FAILED:
        seen = []
        for when, r in readings:
            words = _words(r.counts.get(key))
            if key not in r.counts and not r.complete():
                words = 'not read'
            seen.append(f'{when} {words}')
        verdict = _during(key, by['before the re-link'], by['after the re-link'])
        out.append(f'{_name(key)} during the re-link: {verdict} ({"; ".join(seen)})')
    return out
