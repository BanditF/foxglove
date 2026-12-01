# Stall check (ops)

`scripts/ops/stall-check.ps1` decides whether Foxglove work has stalled. It is a script, not an
LLM run: below-normal priority, a 120 s hard limit, no GUI, two bounded gh reads, no launches (#1126).
`scripts/ops/register-stall-check.ps1` registers it hourly in Task Scheduler (a person runs it
once; `-WhatIf` shows the plan, `-Unregister` removes it). No model runs in the check.

The Hub hears of an alarm through `scripts/ops/stall-watch.ps1`, which it keeps running as a
background command: it waits on `stall-status.json`, prints the first new alarm or `freeze_lifted`
and exits, which wakes the Hub; the Hub acts and arms it again. It also ends after 12 h
(`-MaxHours`), naming the last check time. It must be armed again after a Hub restart.

The watch also reports a dead check (a line starting `h:`): 150 min (`-StaleMin`) of awake time
with no new `last_check`, a status file that was never written included. It adds no loop: at its
own wake-ups (a file change, or every 5 min) the time since the last one counts as awake, unless
it is over 11 min (`-MaxGapSec`), which means the PC slept or no watch ran. After such a gap it
stays quiet for 15 min (`-SettleMin`) so the missed run can happen. The count is kept across
re-arms and the line is said again after 6 h (a clock set back does not hold it). Only watched, awake time counts, so a dead check is
reported only while a watch is armed; a sleep shorter than 11 min counts as awake.

## Run time and limits

A run must stay far under its 120 s limit. Transcripts are listed, only those written in the last
12 h are sorted and opened (older ones only if none of those is work), and only the first 5 or
last 40 lines are read, as bytes from either end (`Read-TranscriptLines`). Do not go back to
`Get-Content -Tail`: on lines of hundreds of KB it takes tens of seconds per file. Long lines are
read whole up to a 64 MB read limit. Past it a tail starts after the first newline inside the limit,
so a line starting exactly there is dropped too, and a final line over 64 MB leaves no lines (a limit
stop in such a file can be missed); `cut_tails` counts these. A tail that cannot be read (locked,
denied, gone, cut short while read, out of memory) is counted in `unread_tails`. If either count is
above 0 the summary line says `stall-check partial:` with the count, not `ok`.

A run that overruns is killed by the watchdog (task result -1), which writes `<name> killed: over
the N s time limit, stopped after M s` to `summary.log`, trying up to 5 times a second apart if the
file is held (every ops script, `ops-common.ps1`).

Output, in `<folder holding worktrees\>\worktrees\_tools\`:

- `stall-status.json`: `last_check`, `stalled[]` (`rule`, `what`, `since`, `confirmed`), `action`
  (`none`, `alarm`, `freeze_lifted`), plus the facts (`progress`, `grace`, `jobs`,
  `disk`, `open_prs`, `strikes`, `alarm`, `cut_tails`, `unread_tails`).
- `stall-alarm.txt`: the alarm lines, only while an alarm is confirmed.
- `stall-state.json`: two-strikes memory. `game-freeze.flag`: if present and no game runs, it is
  removed and `action` is `freeze_lifted`.
- `stall-seen.json`: `at`, `key`, `message` of the last alarm the watch printed. The same alarm
  (ignoring minute and GB counts) is not printed again for 6 h.
- `stall-awake.json`: the watch's count of awake time since `last_check`.
- `stall-test.flag`: if present and no game runs, it is removed and the run raises a test alarm.

Test the whole path, with the watch armed: create `_tools\stall-test.flag`, then
`Start-ScheduledTask 'Foxglove Stall Check'`. It passes when the Hub's push arrives.

Rules: a (no progress >90 min while work exists; grace 60 min after a session start or cleared
freeze), b (open non-draft PR idle >120 min, no cargo/rustc), c (hideout-fuzz or python past 3 h),
e (C: under 50 GB), g (a session, up to 12 h, or subagent, up to 2 h, whose last reply is a
usage-limit error, until 2 h after the limit resets). a, b, c need two runs in a row.

Rule g goes by the limit message's own `timestamp`, never the file's mtime (metadata lines appended
later move it). The reset time is `quotaLimits.resetsAt`, else the first "resets [Nov 30, ]4am" after
the message, read in the PC's time zone. If neither can be read, the message counts until it is 12 h
(subagent: 2 h) old. A message with no timestamp takes the nearest earlier line's, else the file's
mtime. The 2 h after the reset are there because the session stays idle until someone continues it:
a limit that resets between two hourly runs is still reported, and an alarm nobody has seen stays
up that long. The 12 h (2 h) age limit still applies and can end it sooner.

A PR labelled `needs-human`, `needs-decision`
or `blocked` waits on the user and raises nothing; `llmster` is not work. Progress counts the
transcripts of the project folder and its worktree folders, subagents included. A running game
means `none`. Open PRs and the #90 count come from two `gh` reads per run (25 s limit each; the
count is the table rows of the #90 body). If gh fails, `_tools\open-prs.json` and
`user-queue-count.txt` are used while newer than 180 min; with neither,
`prs_known` is false and rule b is never raised. Tests: `scripts\ops\test-ops.ps1` and
`scripts\ops\test-stall-watch.ps1`.

Why not a message from the task: a headless `claude -p` sender runs in another permission mode than
the Hub, so the app holds its message and nobody can approve it, while the send still reports
success (tested 11/30). Do not raise the sender's permission mode to get around the hold.

Limits: nothing reaches anyone while the watch is not armed, or while the Hub is stopped on a usage
limit (the all-models limit included).
