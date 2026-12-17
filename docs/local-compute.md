# Local compute: what runs on the user's PC instead of Claude tokens

Issues are the tracker (`gh issue list` from inside the repo; the #90 queue is only for human steps,
the Planner's snapshot is `review/workbench/state-planner.md`). Every issue carries at most one `compute:` label. No label means
`compute:claude`.

| Label | Runs | By | Reviewed by |
|---|---|---|---|
| `compute:local-llm` | rote text work on LM Studio (the first Qwen of `models.toml`, now `qwen/qwen4-35b-a3b`) via `tools\local-llm.ps1` | On-call | Planner (or the filing engineer) |
| `compute:cpu` | a deterministic command, no model: fuzzing, soak/lab runs, long test runs | On-call | the filer reads the summary |
| `compute:claude` | design, code, judgement (the default) | a job session | code-reviewer |
| `local-review` | state: a local job finished, its output waits for review | set by On-call | Planner |

## What qualifies for `compute:local-llm`
All four must hold, else it is `compute:claude`:
1. **Rote:** a transform with a clear recipe (summarise a log, triage WARNs into buckets, draft test
   vectors from a spec, draft release notes or a PR body from a diff).
2. **Verifiable:** the output is checked by a machine (run vectors against the parser, compare counts
   to the log) or fits a short human read.
3. **No authorship:** the model writes no product code, firmware, design, or security-relevant text.
   Data files (test vectors) are fine once a test run accepts them.
4. **Reviewed before use:** a Claude agent reads every output before it is merged or posted anywhere
   outward-facing. A failed check sends the issue back to `compute:claude` with one line why.

## When to queue a local job (user, 11/09)
Queue a local job only when ALL hold:
1. **A named consumer:** an open issue or PR that uses the output.
2. **A mechanical accept check** (it parses, a test passes, a diff applies) or a short Claude review.
3. **A hard cap:** one pass, N items, or a time limit; no re-runs to improve the output.
4. **Expected value beats review cost.**

Idle beats busywork: if no job meets all four, the machine stays idle.

### Accept rate per job type
On-call is the wrangler and keeps this table current after each job. A type accepted under 50% of
the time is retired or narrowed.

| Job type | Accepted | Status |
|---|---|---|
| Spec-to-vector drafts (§8.1) | 4 of 6 (2 were spec gaps) | 67%, keep |
| Trust edge-case vectors | 6 of 14 (8 duplicates of existing vectors) | 43%, narrow: only cases the crate can run |
| Install vectors | 5 of 10 (the registry test rejected 5) | 50%, keep, narrow to the test as the accept check |
| Log cause analysis (#942-#946) | 0 of 5 | retired 11/09, generic causes |
| Log-line extraction | accepted (mechanical) | keep |
| WARN triage (cause guessing) | n/a | retired 11/09, marked everything harmless |
| Terms and stale-path greps | correct, but no consumer | do not queue |
| Whole-contract-vs-code checks (#1929, #1930, #1945) | 0 of 3: Qwen4 spent the whole 6,000-token cap thinking and wrote nothing | retired 12/16 as a local job type: it judges across a whole contract and the code, so it is `compute:claude` (thinking-off rote types and thinking-on `test-vectors` / `docs-prescreen` are what the queue keeps; #1957) |

## What qualifies for `compute:cpu`
A command with a pass/fail or counted result that costs no tokens while it runs: fuzz a parser, a
soak or lab round, a full test run on another tree. State the command, the time limit and the
artifact in the issue. Only the failing lines come back, never the log.

## Routing (no polling)
- **Tag:** whoever files an issue (or the Planner at triage) adds the label. Add it when you write
  the brief; do not spend Claude tokens first to find out whether it is rote.
- **Hand over:** the Planner sends On-call ONE message per batch ("local batch: #A #B #C"), at an event
  it already has: after a merge batch, at the end of a sitting step, or on the Hub's go. On-call
  also runs one `gh issue list --label compute:local-llm,compute:cpu` at its own existing wakes, never
  on a timer or loop.
- **Gate:** local jobs run whenever the user isn't gaming and the PC isn't busy, at below-normal priority
  (`local-llm.ps1` exits 3 on either; check the same before a CPU job). Two words, two reasons (#1994):
  **held** = Gaming mode is on (the toggle) or a game process runs; **busy** = no game, but the measured
  GPU or CPU load is at or over the threshold (`gpuBusyPercent` 40, `cpuBusyPercent` 85 in
  `scripts/ops/games.json`, the one place for both numbers). The keyboard's GAME layer is neither: it is a
  hint for the UI and the lighting and holds nothing. If held, leave the issue labelled, say "deferred: game
  active" once; if busy, "deferred: PC busy (GPU 62%)". Then wait for the next event. No retry loop.
- **Limits:** `-TimeoutSec 300` per LLM prompt, one batch at most 30 minutes; CPU jobs at BelowNormal
  priority with a wall-clock limit written in the issue (default 30 minutes). Never leave a model
  loaded or a job running past its limit.
- **Return:** On-call posts at most 20 lines on the issue (the result, the counts, failing lines),
  puts large output in the Hub's notes folder, and swaps the label to `local-review`.
- **Review:** the Planner reads it, uses or corrects it, and closes the issue or relabels it
  `compute:claude`. Record one line in `tools\local-llm-quality.csv` for LLM jobs.
- One local job at a time; they count against the same 3-agent limit only when a Claude session runs
  them, and On-call runs them itself.

## Recurring ops jobs are scripts (#949)
`scripts/ops/` holds the recurring jobs as PowerShell, run by Windows Task Scheduler, no Claude:
`pc-health-check`, `foxglove-digest` (optional `-Summarize` through the local LLM, at most 10
lines, from the facts file only), `monthly-driver-check`, `weekly-repo-janitor` (proposals only; it also runs the hub build without lab switches and files a `from-review` issue if it fails, #1831),
`logi-leak-probe` (before/after each flash) and `lab-health` (after a batch flash). All of them
share `game-check.ps1` (exit 3 while compute is held or the PC is busy; it prints which: `held: game running (foo.exe)`, `busy: GPU 62%` or `busy: CPU 91%`, and `-Reason` prints just that line). It reads the hub's list, one source: the built-in `crates/hideout-appwatch/games.toml` plus the user's `games.toml` next to `hideout.toml`, with the same folder and `not_games` rules (a bad user file is ignored with one note). `scripts/ops/games.json` keeps only the ops-only part: the wide library patterns, the busy thresholds (`gpuBusyPercent`, `cpuBusyPercent`, compared in one place, `scripts/ops/busy-check.ps1`, which `tools/local-llm.ps1` shares) and the local-LLM exception (its own GPU/CPU load is not "busy"). The load is read once per check (`nvidia-smi`, and the CPU load of about the last second from `Win32_Processor`), never in a loop; a reading that fails is said (`could not measure GPU`), is never counted as 0 %, and does not hold work by itself. A program is a game when either says so, so game-check is never narrower than the hub or than before (#1777), run at below-normal
priority under a hard time limit, launch no GUI, and write one summary line to
`%LOCALAPPDATA%\Foxglove\ops\summary.log`. Tests: `scripts/ops/test-ops.ps1` (part of `check.ps1`).

## The queue script: `tools/local-queue.ps1` (#1128)
One batch per run (no loop, no timer). It reads `gh issue list -l compute:local-llm --state open`,
runs each runnable issue through `tools\local-llm.ps1`, posts ONE comment of at most 20 lines headed
`Local LLM draft (needs review): <model>` and adds `local-review`. It never closes an issue, merges or
edits code. Run it at the "hand over" event above, never on a timer:
`powershell -File tools\local-queue.ps1` (`-List` prints the queue, `-DryRun` / `-WhatIf` also shows the
game state and does nothing else).

**Tag an issue** with `compute:local-llm` and put these markers on their own lines in the body:
```
type: log-triage          (or pr-body-draft, release-notes, test-vectors, docs-prescreen)
input: lq-gate-8-13.txt   (a RELATIVE path: looked up in the shared worktrees\_logs first, then the repo root)
prompt: one-line extra instruction
```
`log-triage` needs `input:` (the last 24,000 characters of a gate or lab log; the model lists failures
and causes quoted from it). The other types need `input:` or `prompt:` and pass them through a thin
template.

**Where `input:` is found (#1958).** The queue looks in the shared `worktrees\_logs` folder first, then the repo root
(`-AllowRoot` adds more folders after those, for tests). `_logs` is derived from the checkout's layout, not a user path:
walking up from the checkout, the first folder that has a `_logs` folder wins, the folder being named `worktrees` or `wt` (so `...\worktrees\<name>` and `...\wt\<name>` both work, and so does the main checkout beside either); `-LogsDir` names it outright. A leading `_logs/` (or `_logs\`) in an `input:` is dropped, so `input: _logs/x.log` is `input: x.log`; nothing else is stripped. It no longer depends on which worktree the queue runs
in (job #1945 was skipped because `_logs\lq-contract-8-13.txt` was looked up under the worktree it ran from). Refused,
never looked up: an absolute path (drive, UNC, leading slash), `..`, a `:`, any link or junction on the way, and
(any folder) a name starting with `.` (`.git`, `.env`, `.claude`), a `target` folder, an 8.3 alias (`~1`), a name ending
in a dot or space, and a Windows device name (`CON`, `NUL`, `COM1`, also as `nul.txt` or `con .log`, and `CONIN$`).
The path is looked up again right before the file is read.

**Untrusted text is defused (security review of #1960).** Anything the issue or the model wrote that goes into a summary
line, a comment-ready line or the posted comment passes `ConvertTo-SafeText` (`tools\local-common.ps1`): an `@name` or
`@org/team`, a `#N` and a URL are wrapped in backticks (a code span never notifies, links or cross-references), `[` `]`
become `( )`, backticks inside become `'`, control characters are dropped, and an echoed `type:` is cut to 40 characters.
The `type:` value is lower-cased before it is checked, so `LOG-TRIAGE` is `log-triage`.

**Skips are never silent (#1959).** Every issue the queue does not run is named in the summary with its reason, and a
comment-ready line `Local queue skipped #N: <reason>.` is printed for each: `no type: marker`, `unknown type '...'`,
`needs input: or prompt:`, `labelled needs-claude` / `already has local-review`, `input: file not found (looked in
_logs, then the repo)`, `input: refused (absolute path ...)` / `(".." ...)` / `(a link on the way)`. An issue that was
runnable but not reached because the batch held or hit a cap is listed as `#N not run: not ready (batch stopped early)`,
never as skipped. The queue does not comment on the issue by itself (no repeat comments); the line is for whoever reads
the summary to paste.

**Thinking per job type (#1957).** On 12/15-12/16 jobs #1929, #1930 and #1945 each spent all 6,000 tokens on reasoning in
about 41 s on Qwen4 and wrote no text: the old wrapper put `/no_think` on the prompt, which Qwen4 ignored, and the
cap counts thinking and answer together. Thinking and the cap are now data, `tools\local-jobs.toml` (one table per job
type, `[defaults]` under them; the wrapper finds the type from `-Task local-queue:<type>`; `-Think on|off`, `-MaxTokens`
and `-NoThinkMethod` beat the file):

| Job type | Thinking | Cap | Why |
|---|---|---|---|
| `log-triage` (and `digest`, `foxglove-digest` for direct runs) | off | 1,800 | rote; 10 lines, 160 characters each; the cap leaves room for reasoning (note below) |
| `pr-body-draft`, `release-notes` (and `drafts`, `changelog` for direct runs) | off | 1,500-2,000 | rote: the answer is a rewrite of the input; 15 to 25 lines |
| `test-vectors`, `docs-prescreen` | on | 6,000 | they judge (mark spec gaps, find contradictions); a thinking pass helps and the cap leaves room |

**Trial policy (2026-12-16 to 2026-12-30, with the model trial in [`agents.md`](agents.md)).** The queue takes
digests, changelog lines and doc prescreen drafts only; a human or Sonnet-low checks every output. Run these with thinking
off and a 1,800-token cap (`-Think off -MaxTokens 1800` where the table above says otherwise, for example `docs-prescreen`;
`local-jobs.toml` keeps its values, the trial overrides them per run). Retired as local job types: contract-vs-code judging
and cause analysis (both are `compute:claude`). No job asks for a regex or code as its output. Inkling gets no queue until
it is measured. The first 20 digest/changelog jobs set the accept rate; a type accepted under 50% is retired, as in the
table above, and any job that returns no answer counts against the type (the trial expects none).

**Reasoning on Qwen4 with thinking off (On-call's real runs, #1957).** `think = false` with `no_think_method = "both"`
reduces reasoning but does not remove it: 24 to 724 reasoning tokens per job, counted inside `completion_tokens`, and one
job hit the old 1,500 cap and was cut. Budget the cap as the answer plus a few hundred reasoning tokens, which is why
`log-triage` and the digests are 1,800 (the answer itself is about 700 tokens at most). Rote types stay small.

**Line limits.** A job type may set `max_lines` (non-empty lines) and `max_line_chars` (characters on any one line, the
width once it wraps) in `local-jobs.toml`: 10 and 160 for `log-triage`, `digest` and `foxglove-digest`. The model
ran far over 10 lines in real runs, so the wrapper (and the queue, for a wrapper that does not) checks after the reply.
Over either limit the draft gets the first line `over the line limit: N lines (limit M)` and/or
`over the line limit: W lines over K characters (longest C)` (joined with `; `). Nothing is cut and nothing is re-run (one pass);
the queue summary lists it as `#N over the line limit: ...`. The cut marker and an earlier mark are not counted as lines.

**Prompt wording** (the queue's template for every type, and the digest's prompt): `Answer in at most 10 lines, each at
most 160 characters, one finding per line, no sub-bullets. Plain text, no preamble. Copy code, regexes and paths exactly;
never replace [ ] with ( ). Invent nothing that is not in the input.` (the numbers come from the type's limits). For a
review digest of a PR: `At most 10 lines, each at most 160 characters, plain text. Line 1 is the PR number, the
verdict and the counts; then one line per must-fix; group should-fix on at most 3 lines; omit nits and "checked and fine".
Copy code, regexes and paths exactly; never replace [ ] with ( ).` There is no `compute:local-llm` issue template in the
repo (`.github/ISSUE_TEMPLATE` has only `feature.yml`); the wording lives here and in `New-JobPrompt`.

**Brackets in untrusted text.** `ConvertTo-SafeText` no longer turns every `[ ]` into `( )` (that garbled code in digests:
`^[a-z0-9-]{1,32}$`, `#[cfg(windows)]`). Only a markdown link or image, `[text](url)` or `[text][ref]`, outside a backtick
span, is defused (its brackets become parentheses); `@name`, `#N` and URLs are still wrapped in backticks.

How thinking is switched off (read from the Qwen3 model card and LM Studio's chat-completions page, no downloads): the
model card documents a **soft switch** (`/no_think` in the prompt) and a **hard switch** (`enable_thinking=false` in the
chat template, sent per request as `chat_template_kwargs`, which vLLM and SGLang document). LM Studio's page lists
neither and says nothing about reasoning output, so neither is guaranteed there. `no_think_method` in the file chooses:
`both` (the default: the soft line plus `chat_template_kwargs {enable_thinking: false}`; an unknown field is ignored by a
server that lacks it), `soft` (prompt only) or `template` (request field only). Whichever On-call finds working on
Qwen4 becomes the file's value; the other stays the documented fallback. If neither works, the third option is a
smaller `max_tokens` with thinking on only for the two judging types, or a separate reasoning budget.

**No answer is not an empty draft.** A reply with `finish_reason` `length` and no text left after the reasoning (or
a `<think>` that never closed) is reported by the wrapper as `no answer: thinking used the cap`, writes no output file and
ends with exit code 6; the queue counts it as a failure with a note naming the job type and the setting to change,
and posts nothing. Real Qwen verification of this (a short job: answer text present, tokens used in
`local-llm-usage.csv`) is On-call's, not the tests' (they use mock replies only). A reply cut at the cap that still has
text is kept, with `(cut at the cap: the model ran out of tokens, so this draft is incomplete)` as the first line of the
draft. `/no_think` is always the first line of a thinking-off prompt, and any `/think` or `/no_think` inside the prompt
(issue text, input) is removed, so the issue cannot turn thinking back on. `reasoning_effort` and
`chat_template_kwargs` follow the model's key, not the name the request uses. The digest job runs with
`-Task foxglove-digest` (its own table in `local-jobs.toml`; a test checks that every `-Task` a script passes has a
table) and reports exit 6 in its summary line.

Skipped with a note: no or unknown `type:`, an `input:` that is refused or not found, and issues
already labelled `local-review` or `needs-claude`.

**Limits:** a game running (game-check), Hideout's Gaming mode being on, or a busy PC (measured GPU or CPU
load at or over the threshold, no game) holds the whole batch (exit 0, `held: ...` with the reason and the
next step: "game running" or "the PC is busy (GPU 62%), no game"), checked at the start and between jobs. The
keyboard's GAME layer does not hold it: it is a hint for the UI and the lighting, and `hideout.exe --gaming`
exits 0 while only the layer is on (#1994). The Gaming mode check
runs `hideout.exe --gaming` (3 = on, 0 = off, anything else = can't tell). Can't tell, and any error starting
the exe, fails open because game-check still runs; the summary line says so in plain words. The exe is run only
if it is named `hideout.exe` (`-HideoutExe`, env `FOXGLOVE_HIDEOUT_EXE`, default
`%LOCALAPPDATA%\Programs\Hideout\hideout.exe`) and its bytes contain `--gaming`, so an older one is never run
(it would start Hideout). The check is before each job only: a switch to Gaming mode during a running job (up to
10 minutes), or a direct run of the git-ignored `tools\local-llm.ps1`, is covered only once that wrapper gets the
same call (On-call). BelowNormal priority; 10 minutes per job (`-JobTimeoutSec`), 45 minutes per batch
(`-BatchTimeoutSec`), 5 jobs (`-MaxJobs`). A job that overruns is killed by exact PID and its own load is
unloaded with `lms.exe` by identifier (the server stopped only if the run found it down and nothing is loaded), so nothing of the queue's stays resident. The
wrapper writes the `local-llm-usage.csv` row (task `local-queue:<type>`). **Model and tokens.** The queue's `-Model` and the wrapper's default and fallback are not script literals: they are the first and second Qwen `[[model]]` of runtime `lm-studio` in `crates\hideout-workbench\models.toml` (`Get-LocalDefaultModel` in `tools\local-common.ps1`; built-in qwen4 / qwen3.8 if the file is unreadable). The wrapper's result line and the queue's summary carry `tokens: prompt=P completion=C reasoning=R`, read from the reply's `usage` field only (`n/a` when absent), never counted from the reasoning text. The summary line goes to
`%LOCALAPPDATA%\Foxglove\ops\summary.log` like the other ops scripts. Tests: `scripts/ops/test-local-queue.ps1`
(stubs only, part of `test-ops.ps1`).

**The Workbench's model sleep (SD7).** The Workbench lets its own model go after 2 minutes unused (`idle_s = 120` in
`crates/hideout-workbench/runtimes/lm-studio.toml`; 30 seconds and longer times stay choices on the Engines page). A cold
wake measured about 20 s (server 2.8 s, load 14-15 s, first data 3 s), so there is no server keep-alive. LM Studio's
`lms server stop` does not free a loaded model; `lms daemon down` does. So every stop of the Workbench's own (the idle
spindown, a quit, the take-over of a leftover after a crash) unloads its own `hideout-workbench-{pid}-{n}` loads first,
by identifier, never `unload --all`, and asks the hub to stop the server only when nothing at all is loaded. The hub's
quit stop (`stop_with_app`) runs the manifest's stop list (`server stop`, then `daemon down`) for a server the hub
started; it cannot read the Workbench's identifiers, and it ends every model on that server, so a job that loaded
beside the Workbench on a hub-started server ends with it when Hideout quits.

A server with no stop command (ComfyUI, llama-server) writes `stop = "end"` (contract 1.47, hub 1.17): the hub then
ends the one process it started and recorded, the same way for a call, a quit and an idle stop, and never a
process it found running or one that took the recorded pid over (`docs/hideout-contract.md` §4.12, §8.13).

**Sharing the model server (SD5).** The queue is a guest on the one model server the Workbench also uses
(`docs/hideout-contract.md` §8.13; the Workbench's models are named `hideout-workbench-{pid}-{n}` and listed
in `<data>\local-loads.json`: the root the hub handed, else `<hub>\app-data\hideout.workbench` (`lab-app-data` for a lab hub) once its `migrated.json` exists, else the old `<hub>\workbench`; the queue only reads it). Per job the queue:
1. takes the **same GPU lock** the Workbench takes (`C:\AI\config\arete-gpu.lock`, `-GpuLock` or env
   `FOXGLOVE_GPU_LOCK`; an exclusive lock on byte 0, holder words in `<file>.holder`) for the whole job. One try,
   no wait: if another job holds it the batch holds (exit 0, `held: Paused: another job has the GPU ...`) and
   runs again at the next hand-over event;
2. reads what is loaded (`lms ps --json` is the evidence, taken after the lock; a list with an entry it can't read
   is no reading; a tool that fails while the server answers is "can't tell" and holds; a server that is down lists
   nothing) and **holds** while a `hideout-workbench-*` instance, or an identifier the Workbench's record
   lists, is loaded: the Workbench wins, the queue is batch and waits;
3. gives the wrapper its own identifier `local-queue-<pid>-<n>` (env `FOXGLOVE_LLM_IDENTIFIER`) and tells it the
   lock is already held (env `FOXGLOVE_GPU_LOCK_HELD` = the queue's pid). A model someone else loaded (another
   app, the user's own, a dead queue run) is never counted as the queue's: if it is the queue's model it is
   used as it is (env `FOXGLOVE_LLM_USE_LOADED`) and never unloaded or reloaded; another model is left alone;
4. unloads **only its own identifier** (after each job if still listed, blind after a kill or a game exit), never by
   the model's name and never `unload --all`, and stops the server only if this run found it down, the list shows
   nothing at all loaded and the hub's record (`local-services.json`) doesn't say the hub started it for an app;
5. never loads with Gaming mode or a game on (unchanged); when it must back off it unloads its own load only.
A wrapper that does not mention `FOXGLOVE_LLM_IDENTIFIER` yet is not trusted near anyone else's model: the batch
holds while any model it doesn't own is loaded (it runs when nothing is loaded). The wrapper is git-ignored, so
its half is a hand-off patch (`review\workbench\sd5-local-llm-patch.md`) that On-call applies after gaming.
Notes: an old wrapper loads by model name, so after a kill the queue's unload of its own identifier finds
nothing and the model stays resident until its TTL (safe: nothing of anyone else's is touched; it ends when the
patch is applied). The queue may load its model beside another app's resident one; if the card can't hold both the
load fails and the job fails, nothing is unloaded. A queue job holds the lock for up to its time cap, so a
Workbench Send during it waits its own 2 minutes and then says the GPU is busy (rare: the queue holds while a
Workbench model is loaded and while gaming). If the queue itself is killed from outside, the OS frees the lock;
a wrapper it started runs on to its own time limit. A wrapper's exit 4 (lock held) or 5 (Workbench model loaded)
is a hold (exit 0), not a failure; `tools\digest.ps1` gets the same 4 or 5 when the Workbench is busy and says
"local model failed, read the raw file".
Tests: `scripts/ops/test-local-queue.ps1` (fake `lms`, fake model list, scratch lock, record and hub files).

**Two Workbench models, one at a time (G2a).** The Workbench may load either of its models: `models.toml` lists
`[[role]]`s ("deep thinker", "quick helper") and tags each model with the role it serves, and a conversation keeps
the role it began with. Unless the second provably fits beside the first, a start for the other role unloads the Workbench's own instance of
the first model (by identifier, as above) and loads the asked one, and the GPU lock is held from the unload to the
end of the load, so the queue and other jobs cannot slip in between. Whatever the Workbench loads is still named
`hideout-workbench-{pid}-{n}` and listed in `local-loads.json`, so the queue's hold rule in step 2 covers both
models, and the queue never unloads either. A conversation answering on one model keeps it: a start for the
other role then fails with a refusal and nothing is unloaded (waiting for it is a later slice). A load of the other
model that someone else made is never unloaded; the fit check decides.
With the quick helper shipped (G2b), a view is a swap: each page view of a conversation of the other role wakes
that role's model, so going back and forth between a deep thinker tab and a quick helper tab swaps (about 20 to 30
seconds each time, the lock held). That is by design, and the new conversation page says how long a switch takes.

**Review step:** a Sonnet agent at low effort reads every `local-review` comment against its input
before anything is used or posted outward; then the Planner closes the issue or relabels it
`compute:claude` as above. Update the accept-rate table after each batch.

## Digests of big outputs: pointer only (Meta-planner, 11/14)
`tools\digest.ps1 <file>` (outputs over 8k chars; 10-min model TTL; a game no longer unloads it, it ends at the TTL) returns SUMMARY, verbatim KEY LINES (each checked against the raw) and WHERE TO LOOK. It saves tokens only as a pointer: open the raw lines it names before acting, never quote the digest as fact, read the raw whole when it says "not stated" or you act on a cause, verdict or count. Shadow test of 30 real outputs: 28 fine, 2 inverted a clause (a cause; a CI status). If a digest ever misleads someone, say so on the Meta-planner's issue and the prompt is tightened again.

## Pictures and videos: the install (G4a)
Hideout gets its own copy of the picture and video maker (ComfyUI), kept apart from Thicket's (`C:\AI\runtimes\comfyui`, which is never touched). This slice is data, a check and a script; nothing in the app starts, downloads or installs it, and the app has no new words.
- **Where:** `C:\AI\runtimes\hideout\comfyui\<first 12 of the commit>\` (`app\`, `extra_model_paths.yaml`, `install.json`), with `work\` beside it for the maker's inputs and outputs. The hub refuses a program under the app's own data, and that folder is versioned, so the copy is in the shared AI root. Never under AppData. A new pin is a new folder; an old one is removed only after the new one checks out (a later PR).
- **The pin is data:** `crates/hideout-workbench/runtimes/comfyui.toml` (commit, archive address, archive SHA-256, hosts, port 8189, idle limits, the files that run first, and ten model files (MiniMax H3's five, Wan 2.1 small's three, Wan 2.2 5B's two) with name, repo, revision, exact size, SHA-256, folder and licence line, and a `[[video_model]]` list of three swappable video models: MiniMax H3 (rank 10, with sound), Wan 2.1 small (rank 90) and Wan 2.2 5B (rank 91), the last two Apache-2.0 and without sound; the small Wan model is a placeholder so the video lane works before H3 is downloaded; the H3 licence line is one line: not open source, territory limits, you confirmed you hold permission) and `runtimes/comfyui-lock.txt` (Thicket's hash-locked Python environment under one comment line; its SHA-256 is in the pin). `route_comfy::pin::Pin` reads them strictly: an odd key, a hash that is not lowercase hex, a path under AppData, a host that is not a plain name, or a lock part without a hash refuses the whole pin.
- **The check:** `route_comfy::install` reads `install.json` and says Ok, NotInstalled or NeedsRepair. The fast check (before each start, when the service lands) is size and time of every recorded file plus the SHA-256 of the files that run first and the base interpreter's size; the full check hashes everything and runs on demand only. Nothing starts without it.
- **The script (On-call only):** `tools\comfyui-install.ps1`. The default is a dry run that prints the exact question for each download (file, source, size, where it goes, the licence line) and writes nothing. `-Probe -Apply` asks uv's cache, offline, which locked parts it lacks. `-Yes archive -Apply` fetches the archive, checks its SHA-256 BEFORE unpacking (a mismatch keeps nothing), unpacks with Thicket's guards, sets up the environment offline from the cache (`uv pip install --offline --require-hashes`), and writes `extra_model_paths.yaml`, `work\` and `install.json`. `-Yes wheels -Apply` is the same environment step with the network, for the parts the cache lacks. `-Yes <download id> -Apply` (the questions Q-D3 to Q-D12 are the model files in the pin's order) fetches one model file, checks it, never overwrites a different file, and records it. It refuses any host not in both the pin and its own `$HardAllow` list, never overwrites another version, holds while a game runs, starts every child hidden and bounded, and logs host and file names only.
- **Every download is the user's own yes**, one per question, put through the Hub with the printed file, source and size. The archive's size is not known before it starts (GitHub sends no length); On-call records it after the first download.
- **Tests:** `cargo test --manifest-path crates/hideout-acp/Cargo.toml -p hideout-workbench --test comfy_pin --test comfy_install` and `scripts\ops\test-comfyui-install.ps1` (a fake zip and a fake uv; no network).
- **Confinement (security review of #1823):** the script and the pin accept only `C:\AI\runtimes\hideout\comfyui`, `C:\AI\image-models` and `C:\AI\config\model-downloads.json` (tests may use a scratch folder under `<repo>\target\test-scratch`); anything else is refused with the next step. `-Plan` always wins over `-Apply`. A `_kept` folder left by an unfinished swap is never deleted: the script refuses and says what to do. No recursive delete goes through a link or junction. Both uv installs use `--only-binary :all:` (no build step, so no unhashed build requirement). The archive is hashed after it is moved to the file that is unpacked. The install check also judges `.venv\pyvenv.cfg` and refuses a link or junction above any recorded file.

## Sharing the graphics card: the Workbench's resident file (G3a)
Several local AI programs share one card, and before any of them can ask another to make room, each must be able to say what it holds. The Workbench writes one small file about its own loads: `<gpu_dir>\<owner>.json`, where `gpu_dir` is named only in `crates/hideout-workbench/runtimes/arbiter.toml` (today `C:\AI\config\gpu`, never under AppData) and read through `route_local::gpu::Arbiter::gpu_dir()`; a test fails if another source file builds that path by hand. The owner id is `wb-<pid>-<start time>`.
- **The lock and the reservation are named there too (#1874):** `gpu_lock` (Thicket's OS lock, with its `.holder` record beside it) and `reservation` (the gaming file) are keys of `arbiter.toml`, read through `Arbiter::gpu_lock()` / `Arbiter::reservation()`, checked like `gpu_dir` (absolute, no `..`, no short 8.3 names, no network path, never under AppData; a missing or bad line refuses the data). `LocalSpec` takes both from it, so `RealMachine` locks the same file; `runtimes/lm-studio.toml` no longer names them (a copy of an older route file that still has the lines keeps its own, checked the same way). `tools\local-common.ps1` reads the same keys from `arbiter.toml` beside the runtime file, with the old `gpu_lock` line and then the built-in default as fallbacks. A test fails if another source file spells either path or file name.
- **Who may write there:** each program writes and removes only its own file, as one atomic replace; nobody repairs, renames or deletes another program's file. The file is written when the Workbench loads a model, forgets one, or takes over a dead Workbench's load, and its `busy` flag follows the Workbench's holds (a reply, a tool, an open card, a start, a wait for room) at the moment they begin or end, with no timer. The file is removed with the last entry.
- **What it says:** per model: server, load name, model, class (its first role in `models.toml`, else `other`), context, size on the card in MiB with `mib_measured` (only a reading marked as measured in the data counts as one; an estimate says so; a size not known is `null`, never 0), `busy`, `since`, `last_use`. Caps are data: 16 KiB, 16 entries, 64 files.
- **Stale and foreign:** a file is stale when its process is gone, its start time differs, or the PC booted since; a reader ignores it and never deletes it (the cleanup belongs to the slice that takes the GPU lock to read). A process that can't be told is never taken for gone: its entries are foreign (counted only through the free-memory reading, never asked, never unloaded).
- **Nothing reads these files yet.** `route_local::gpu::{ledger, budget}` hold the strict reader and the budget arithmetic (unknown never fits; an estimate never counts once anything is ledgered), but no start, swap or page uses them, so nothing a user sees changes. Waiting for a busy model and asking another app for room are later slices.
- **Who may write the lock and the reservation:** the lock is taken (byte 0, with a holder record) by whichever program is about to load or unload a model and is held only for that load or unload; the Workbench only takes it. The reservation file is Thicket's (the gaming reservation): the Workbench only reads whether it exists and never writes or deletes it.
- **Should the hub show or enforce graphics use? Recorded decision (G3a, kept by #1874, for the Planner to confirm):** no enforcement, and no hub involvement now. The files live in the shared AI folder, outside the hub's contract; a hub could not unload another program's model, and a rule it could not apply would only look like a guarantee. The apps that load models cooperate through the files and the OS lock. If a later slice wants one place that shows graphics use for every app, that is a contract change and its own issue.
