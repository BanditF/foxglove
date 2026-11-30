# Stall check (ops)

`scripts/ops/stall-check.ps1` decides whether Foxglove work has stalled. It is a script, not an
LLM run: below-normal priority, a 120 s hard limit, no GUI, two bounded gh reads, no launches (#1126).
`scripts/ops/register-stall-check.ps1` registers it hourly in Task Scheduler (a person runs it
once; `-WhatIf` shows the plan, `-Unregister` removes it). No model runs in the check.

The Hub hears of an alarm through `scripts/ops/stall-watch.ps1`, which it keeps running as a
background command: it waits on `stall-status.json`, prints the first new alarm or `freeze_lifted`
and exits, which wakes the Hub; the Hub acts and arms it again. It also ends after 12 h
(`-MaxHours`), naming the last check time. It must be armed again after a Hub restart.

Output, in `<folder holding worktrees\>\worktrees\_tools\`:

- `stall-status.json`: `last_check`, `stalled[]` (`rule`, `what`, `since`, `confirmed`), `action`
  (`none`, `alarm`, `freeze_lifted`), plus the facts (`progress`, `grace`, `jobs`,
  `disk`, `open_prs`, `strikes`, `alarm`).
- `stall-alarm.txt`: the alarm lines, only while an alarm is confirmed.
- `stall-state.json`: two-strikes memory. `game-freeze.flag`: if present and no game runs, it is
  removed and `action` is `freeze_lifted`.
- `stall-seen.json`: `at`, `key`, `message` of the last alarm the watch printed. The same alarm
  (ignoring minute and GB counts) is not printed again for 6 h.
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
