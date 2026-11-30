# Stall check (ops)

`scripts/ops/stall-check.ps1` decides whether Foxglove work has stalled. It is a script, not an
LLM run: below-normal priority, a 120 s hard limit, no GUI, two bounded gh reads, no launches (#1126).
`scripts/ops/register-stall-check.ps1` registers it hourly in Task Scheduler (a person runs it
once; `-WhatIf` shows the plan, `-Unregister` removes it). The task runs `stall-check-wake.ps1`,
which runs the check and, only when `action` is not `none`, sends the lines to the Hub through a
headless `claude -p` (Haiku, found in the desktop app's own folder on every run).

Output, in `<folder holding worktrees\>\worktrees\_tools\`:

- `stall-status.json`: `last_check`, `stalled[]` (`rule`, `what`, `since`, `confirmed`), `action`
  (`none`, `alarm`, `freeze_lifted`), plus the facts (`progress`, `grace`, `jobs`,
  `disk`, `open_prs`, `strikes`, `alarm`).
- `stall-alarm.txt`: the alarm lines, only while an alarm is confirmed.
- `stall-state.json`: two-strikes memory. `game-freeze.flag`: if present and no game runs, it is
  removed and `action` is `freeze_lifted`.
- `stall-delivery.json`: `at`, `delivered`, `why`, `claude`, `message` of the last send. `delivered`
  is true only when `SendMessage` reported success; a failed send exits 1 (the task's last result)
  and is retried on the next run. An identical alarm already delivered is not resent for 6 h.

Test the path to the Hub: `powershell -File scripts\ops\stall-check-wake.ps1 -TestAlarm`.

Rules: a (no progress >90 min while work exists; grace 60 min after a session start or cleared
freeze), b (open non-draft PR idle >120 min, no cargo/rustc), c (hideout-fuzz or python past 3 h),
e (C: under 50 GB), g (a session, up to 12 h, or subagent, up to 2 h, whose last reply is a
usage-limit error). a, b, c need two runs in a row. A PR labelled `needs-human`, `needs-decision`
or `blocked` waits on the user and raises nothing; `llmster` is not work. Progress counts the
transcripts of the project folder and its worktree folders, subagents included. A running game
means `none`. Open PRs and the #90 count come from two `gh` reads per run (25 s limit each; the
count is the table rows of the #90 body). If gh fails, `_tools\open-prs.json` and
`user-queue-count.txt` are used while newer than 180 min; with neither,
`prs_known` is false and rule b is never raised. Tests: `scripts\ops\test-ops.ps1` and
`scripts\ops\test-stall-wake.ps1`.

Limit: if the account's all-models limit is used up, neither the wake nor the Hub can run;
`stall-delivery.json` then shows `delivered: false`.
