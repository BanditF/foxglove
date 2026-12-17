# Foxglove roles (`.claude/agents/`)

Each file in `.claude/agents/` is one role on the team. Instead of a session staying open all
day, a role is a file, and work runs as one short job per issue that starts from the right file and ends with
a PR. Standing sessions: **1 · Hub** (the user's contact), **2 · Planner** (queue and merges) and
**7 · On-call** (hands on the keyboard). Everything else starts on demand.

| Role | File | Runs as |
|---|---|---|
| Planner: roadmap, briefs, merges | `planner.md` | the standing Planner session |
| App engineer | `app-engineer.md` | a job session per issue |
| Firmware engineer | `firmware-engineer.md` | a job session per issue |
| Art & content | `art.md` | a job session per issue |
| Product designer (UX): flows, IA and naming, mockups, specs | `product-designer.md` | a job session per flow or audit (specs and issues, no production code) |
| On-call: flashing, sittings, PC chores | `on-call.md` | the standing On-call session only, never a subagent |
| Test lab | `test-lab.md` | a subagent, or a job session for harness work |
| Scout: hardware and prior art | `scout.md` | a subagent (research comes back as a report) |
| Host health: disk, memory, GPU, builds | `host-health.md` | a subagent, or a job session for tooling |
| Code reviewer | `code-reviewer.md` | a subagent, the merge gate (Fable, high effort) |
| Release | `release.md` | a subagent |

## Models and sessions (token levers #1123, #1124, #1125, #1127)
- **Model per role (two-week trial, 2026-12-16 to 2026-12-30, details below).** Engineers (app,
  firmware) and test-lab run on Sonnet at medium effort; an engineer task that failed once on Sonnet
  gets one retry on Opus at high effort. Code-reviewer, product-designer and security review run on
  Fable at high effort, as subagents only. A brief names the model it wants when it differs from the
  role file.
- **Standing roles, disposable incarnations.** Hub, Planner and On-call are standing roles, but
  the session that fills a role is replaceable. They run on auto-compaction and are not restarted at
  a context size. The Hub restarts a role (the role's session, never the Hub's own) when any of
  these holds: a milestone has just completed; the session has handled about 1,500 messages or run
  about 24 hours; or a repeated or forgotten post is observed (the same comment twice, or a promise
  that was dropped). It restarts only with nothing in flight (no open gate, no running job, no
  detached wake pending). Each role keeps `review/workbench/state-<role>.md` (template:
  `review/workbench/state-TEMPLATE.md`: in flight, waiting on, posted-already ledger, promised, next
  3 actions) and rewrites it at every milestone, not only before a restart. A fresh session reads
  `RESCUE.md`, its role file, its state file and the `gh` labels, then echoes its promises back
  before it acts. Check the posted-already ledger and `gh issue view --comments` before posting
  anything. Every detached job (a gate, a long run) registers a wake (Monitor or a background
  command's exit) instead of relying on nudges. Job sessions stay single-issue.
- **One session per issue.** A retry goes to the same session by `SendMessage`, or the Planner
  writes a root-cause brief. Before starting any session run `gh pr list --state merged --search "<issue>"`
  to avoid redoing merged work. A third session on one issue needs the Hub.
- **No standing session runs on Fable.** One limit message stops a session, and it cannot restart
  itself (60 h lost, 11/26 to 11/28).
- **Usage limits: the Hub unsticks.** When a peer reports "You've hit your ... limit", or a
  "Stall check:" message names one, the Hub switches that session's model (`set_session_model`)
  and sends it "continue"; a stopped subagent is re-run on another model. On any other
  "Stall check:" line it acts, and if it cannot, sends the user one push notification.
- **The Hub keeps the stall watch armed:** `scripts/ops/stall-watch.ps1` from the `ops-main`
  worktree, as a background command, started again after every wake and every Hub restart.
  The "Stall check:" lines come from its output ([`ops-stall-check.md`](ops-stall-check.md)).
- **The Hub runs Sonnet at low effort** (it had been running at medium; the setting changes at the next Hub restart) and relays batched blockers and milestones only; routine
  status goes to files in the notes folder.

## Model trial (2026-12-16 to 2026-12-30)
Hypothesis: spend Fable-pool capacity on reviews and design, keep standing sessions on Sonnet, and
use local models only for bounded, checkable jobs. Approved by the user 2026-12-16; it ends
2026-12-30 and is then kept or reverted.

| Role | Model | Effort |
|---|---|---|
| code-reviewer, product-designer, security review | Fable (subagents only; no standing session runs on Fable) | high |
| Hub | Sonnet | low |
| On-call | Sonnet | low |
| Planner | Sonnet | medium; Opus at high effort only for G-series design briefs |
| Engineers (app, firmware) | Sonnet | medium; one retry on Opus at high effort after a Sonnet failure |
| Weekly architecture / janitor review | Fable or Opus | high |

- **Turn cap.** Each agent gets about 150 requests per task; at the cap it stops and reports
  where it is rather than continuing.
- **Local models** (Qwen4, see [`local-compute.md`](local-compute.md)): digests, changelog lines and
  doc prescreen drafts only, with thinking off, a 1,800-token cap and a Sonnet-low review of every
  output. Retired: contract-vs-code judging and cause analysis. No regex or code outputs.
- **Measures** (the Hub records them weekly on a `model-trial:` line in `babysit-log.md`): Fable
  pool %, all-models %, requests per merged PR, review rounds per PR, should-fix findings that
  reached main, merged PRs per day, idle nudges per day, local accept rate and no-answer count.
- **Week 2:** try Planner on medium with Opus-high briefs for G-series design only, and compare
  cost per merged PR with the 11/30 baseline.
- **Not yet verified:** whether a role file's `model:` line binds for generically spawned agents
  (to be measured later, not assumed); per-session cost (there is no ledger, the 11/30 figures are
  estimates); rework by role; the effect of Fable use on the all-models limit.

## Talking to the Hub (Planner and On-call)
- The Hub only sees what you send it with `SendMessage`. Send ONE line at each milestone: PR opened,
  merged, blocked, design note or report ready. No one-word interim replies.
- Never end a turn while your own PR is in the gate: wait on its result (events, bounded),
  merge if the local gate is green, then continue with the next queue item in the same turn. End a turn only when the
  queue is empty, you are blocked, or weekly usage hits 99% (the only usage stop).

## Reaching the user
- **A blocking question goes in the Hub's message text**, not only in a dialog, **plus one push
  notification.** Push for blocking questions only (the stall alarms above are the other case).
- **The Planner always holds one item that needs nothing from the user.**
- **At-PC steps are batched** into the one list on #90, never asked one by one across the day.

## Feature requests: research & scope gate

Every feature request goes through three steps before a job is briefed:
1. **Scope:** the Planner checks it against [`scope.md`](scope.md). Out of scope is closed with
   the reason; unclear gets `needs-decision` and goes to the user through the Hub.
2. **Research:** the Scout writes it in the issue body's Research section, or as a comment headed
   "Research" (either counts), in order: **Reuse** (open-market code or
   crates and their licence), **Emulate** (patterns in existing software), **Design our own**
   (only when the first two come up empty).
3. **Design and build:** only then does the Planner brief an engineer.

New feature issues use the Feature template (`.github/ISSUE_TEMPLATE/feature.yml`). Bug fixes
skip the gate.

## Starting a job

The Planner (or the Hub) starts one session per issue with a brief like:

> You are the **firmware-engineer** for BanditF/foxglove. Read `.claude/agents/firmware-engineer.md`
> and your memory `~/.claude/agent-memory/firmware-engineer/MEMORY.md` first. Task: #NNN ...
> Done = a PR that passes `scripts/check.ps1`, reported "ready to merge" to the Planner.

**The merge gate is local (12/16).** A PR merges when `scripts\check.ps1` is green on its own head,
rebased on current `main` (the Planner's `scripts/merge-pr.sh` runs it; the On-call and every other
role only report "ready to merge"). GitHub's cloud checks (`pr-checks`, the firmware and simulator
builds) are **advisory**: a cloud-only failure never blocks a merge, for example a Docker Hub
`429 Too Many Requests` on the firmware image pull (#2001). Look at them with `gh pr checks <n>`;
the gate prints `pr-checks-advisory: N cloud check(s) failing` for them. `main` has no branch
protection or ruleset that requires them. A local firmware build for firmware-touching PRs is
tracked in #2009.

Each job makes its own worktree in `C:\Users\fuchs\splitkeeb\worktrees\<name>`:
`git -C C:/Users/fuchs/splitkeeb/foxglove worktree add -b <branch> ../worktrees/<name> origin/main`.
Never put one inside the repo, including `.claude/worktrees/`: from a nested `app/`, cargo finds the
main checkout's workspace and refuses to build. `scripts/clean-worktrees.ps1` frees merged ones.
Logs and scratch files go in `worktrees\_logs\`, not loose in `worktrees\`; the cleanup prunes
both after an hour.
Scripts go in worktrees\_tools\, never worktrees\_logs\ (an hourly cleanup deletes files there).
After a `git worktree move`, delete that worktree's target dir (or `CARGO_TARGET_DIR`) before the
next gate. Test binaries bake `env!("CARGO_MANIFEST_DIR")` in at the old path and fail only in the
full run (plugin-api's `schema_is_current`, #361).
From a terminal the same job is
`claude --agent firmware-engineer`. A subagent role (test-lab, scout, host-health,
code-reviewer, release) is called from any session with the Agent tool.

## Local compute

Rote, verifiable work (log summaries, triage drafts, test-vector drafts) and token-free CPU jobs
(fuzzing, soak, long test runs) are labelled `compute:local-llm` / `compute:cpu` and run by On-call
on this PC, reviewed by the Planner. Everyone tags new issues and checks eligibility before spending
Claude tokens. Rules, gates and routing: [`local-compute.md`](local-compute.md).

## Build cost

The PC is shared with the user, and every gate is minutes of full CPU (the PC impact report,
2026-10-26). So:
- **Iterate with fast checks only:** `cargo check` or `cargo clippy` on the crate you changed
  (`-p <crate>`, or `--manifest-path app/Cargo.toml`), through `scripts/build-slot.ps1`.
- **Run the full `scripts/check.ps1` once**, just before opening the PR. Run it again only after
  a code change, never for a PR description, docs or comment edit.
- **Reuse one warm worktree** (and its target dir) for a series of small fixes: branch each fix
  from `origin/main` inside it (`git switch -c <branch> origin/main`) instead of adding a fresh
  worktree per tiny change.
- **Builds run at BelowNormal priority:** `scripts/build-slot.ps1` (and so `check.ps1` and
  `merge-pr.sh`) drops the slot's process to it and cargo inherits it, so the desktop stays
  smooth during a gate. Jobs and the two slots are unchanged.
- **cargo-nextest runs the crates tests** (about 90 s faster; one process per test, so a test that
  leaves a module running shows as LEAK and must end it, see `crates/hideout-supervisor/tests/common`).
  Install once per machine: `cargo install cargo-nextest --locked`. `check.ps1` looks for
  `cargo-nextest` on PATH, then in `_tools\perf-bin\bin` or `worktrees\_tools\perf-bin\bin` of
  the checkout's parent folders, and logs which runner it used; without it the crates tests run on
  `cargo test`. Doc tests stay on `cargo test --doc`; the app tests stay on `cargo test`.
- **Guards in the gate** (code governor): `cargo fmt --check` (crates and `app/src/foxglove`),
  `cargo deny` (licences, advisories; `deny.toml`, `app/deny.toml`), and a size budget that lists
  functions over 120 lines and files over 1,500 (warnings only). PRs use
  `.github/pull_request_template.md`.
- **The feature-off hub build is path-filtered** (#1831). The stage `hub: build without lab switches`
  (`scripts/hub-feature-off.ps1`: clippy and tests of the six hub crates with `--no-default-features`,
  the installed hub's build; 2 to 6 minutes) runs in `check.ps1` only when `scripts/feature_off_filter.py`
  says the diff can affect it, and `check.ps1` prints one line, `hub: build without lab switches: RUN: <why>`
  or `SKIP: <why>`. It runs when `FOXGLOVE_FULL_GATE=1`, when there is no diff to judge, when the diff
  touches `scripts/check.ps1`, the filter or the stage script, `scripts/build-hideout-installer.ps1`,
  `Cargo.lock`, the root `Cargo.toml`, `rust-toolchain.toml`, `.cargo/config*`, the `Cargo.toml` of a hub
  crate (`hideout`, `-registry`, `-router`, `-services`, `-shell`, `-supervisor`), or any `.rs` or
  `Cargo.toml` file that mentions `lab-switches` (in its new text or at the merge base): every
  `cfg(feature = "lab-switches")` and `cfg(not(feature = ...))` site and every feature table. Docs, Markdown,
  python, other scripts and Rust files with no such cfg skip it. The backstop is the weekly janitor
  (`scripts/ops/weekly-repo-janitor.ps1`), which always runs the stage and, if it fails, files one
  `from-review` issue (none while an open one has the title). Tests: `scripts/test_feature_off_filter.py`
  and `scripts/ops/test-janitor-feature-off.ps1`. Ungated code that newly uses a gated item is the one
  gap; the janitor finds it within a week.
- **Remove a finished worktree on merge:** `git worktree remove <dir>` plus its target dir, or
  `scripts/clean-worktrees.ps1 -Apply`.

## Restart parity

A fact Foxglove publishes (the live feed, health, the tray, an API answer) must come back the same
after the app restarts or the keyboard reconnects, while the keyboard keeps going (#1053, from the
Live Board "NO FRAMES after restart" retro: `Snapshot.sent` was in memory only).
- **Each in-memory field a published fact depends on** is one of: **persisted** (the store),
  **derived** (read again from the device on connect), or covered by a test that starts with the
  field cleared. The PR template asks: "State lost on restart/reconnect: persisted / derived / n/a".
- **Tests may not hand-build the state their own restart loses.** A test that writes
  `sent: Some(..)` (or a store section) by hand and then checks the published fact proves
  nothing about a restart. Establish the state through the feature's real commands, restart,
  and check the fact again.
- **Unit level:** `restart_parity` in `art_service.rs`'s contention tests: establish on a first
  service over the fake board, stop it, start a fresh one on the same board and settings folder,
  and wait (on snapshot changes) for the same facts. First case: `restart_parity_a_pushed_set`.
- **Lab level:** `labkit.restart_parity(app, check, name, establish, read)` with `App.restart()`
  (same temp config folder, one restore guard per test app) in `scripts/lab/restart_parity.py`.
  To add a case for a state-publishing feature: write `establish()` (an API call or UI flow,
  never a store write by hand) and `read(want)` (event-driven, bounded: the feed's pushed
  messages, an API answer, a `facts.changed` event), add it to `CASES`, and test the pure parts
  in `scripts/test_restart_parity.py`. On-call runs it (`FOXGLOVE_APP_OK=1`).
- **Check the published field, on the wire's own shape.** The unit test reads the fact from what
  is sent (`live_feed::art_messages`: the feed's JSON), not from the service's snapshot; the lab
  fold's tests read message fixtures (`scripts/lab/fixtures/*.jsonl`) that a Rust test builds
  with `Message::json`, never hand-made dicts (#1075: a fold read `state` messages as nested,
  a shape the feed never sends, and its own test made the same mistake).
- **Health:** a published fact the keyboard can contradict gets a read-time health row comparing
  the two (`live_parity`'s `feed_art`: the keyboard shows art, the feed has `art: null`).

## This PC's values (`tools/local.toml`)

The dev tooling's machine-specific values live in one place, `scripts/local_config.py`: the
halves' USB serials (`foxglove_flash.py`, foxglove-lab), the flasher's rollback folder, the
workspace folder (for scheduled-task prompts and personal scripts) and the worktree root
(`merge-pr.sh`). Its defaults are this PC's, so nothing changes here. On another PC, copy
`tools/local.example.toml` to `tools/local.toml` in the workspace folder (next to the main
checkout) and edit it, or set the environment variable named next to each key.
`python scripts/local_config.py show` prints what the tools will use. A scheduled-task prompt
can start with `python <repo>\scripts\local_config.py get workspace.root` instead of a fixed path.

## Memory

Every role keeps `memory: user`: `~/.claude/agent-memory/<role>/MEMORY.md` on this PC, shared by
every job in that role whatever its worktree. A subagent or `--agent` run loads it
automatically; a desktop job session reads it as its first step. Add a lesson when you learn
one, prune what is stale, keep it under 200 lines. Open work goes in issues, not memory.

## Rules the hooks enforce

`.claude/settings.json` runs `scripts/hooks/guard.py` before every shell command. It blocks a
flash outside On-call, a Foxglove launch without On-call's OK, a second listener on a busy port,
a PR or push to the wrong base, a worktree outside `splitkeeb\worktrees\`, and a cargo build
outside a build slot (`scripts/build-slot.ps1`; `check.ps1` takes one itself). Each message says
the one deliberate way past it.

## Tests never touch a real host

A test or mutation script never downloads, fetches, installs or opens a connection to a real host (#1855: a mutation check once fetched the real ComfyUI archive). What holds today, and what does not:

- `tools/comfyui-install.ps1` refuses its test-only parameters (`-RootOverride`, `-ModelsOverride`, `-Uv`, `-ArchiveFile`, `-OpsScripts`, `-PinFile`, `-LockFile`, a non-default `-ModelRecord`) unless test mode is on (any non-empty `FOXGLOVE_TEST_MODE`; exit 2, one plain line). In test mode it refuses every host that is not a fake (`fake.test`, `*.fake.test`, loopback), serves a fake host only from a downloader script (`FOXGLOVE_TEST_DOWNLOADER`: a rooted `.ps1` file under `target	est-scratch`, no link on the way), runs only a fake uv from scratch, and a second wall refuses every connection. Removing the root confinement, or the download guard, keeps the network closed (tested on copies of the script whose network call is cut off). Removing test mode itself is not covered by those walls: that is why the parameters are refused without it and why the lint below insists a test sets it.
- `scripts/test_no_real_hosts.py` reads every test file (`test_*`, `test-*`, `*mutat*`, `tests/` folders, `tests.rs`) and the `#[cfg(test)]` module of every Rust source file, and fails on: a URL whose real host (userinfo and port dropped) is not loopback or reserved, `git@host:` addresses, the common network verbs (web cmdlets, curl, BITS, urllib/requests, git fetch/clone/pull/push, gh, cargo build/test/fetch/install, pip/uv/npm/yarn/winget, ping, TcpClient, getaddrinfo), an HTTP client crate (`ureq`, `reqwest`, ...), a `TcpStream::connect` that is not loopback, and a test that names `comfyui-install.ps1` without `FOXGLOVE_TEST_MODE`. It does not catch a host built at run time, a spelling outside those lists, a helper that is not named like a test, or other languages: it is a net for the common forms, not proof.
- A justified use goes in `scripts/test_real_hosts_allowlist.txt` with a pattern for that exact line and a reason; a new call in the same file still fails, and a pattern that matches nothing fails too.
- The app's real HTTP client (`ureq`, in `update.rs` and `catalog_refresh.rs`) is reached from tests only through `lab_run()` (#1528), a single guard; those tests name `example.invalid` hosts, so removing the guard still reaches nothing.
- Write a test that can download as the install test does: set test mode first, use fake hosts, `-ArchiveFile` or a fake downloader, stub exes, loopback listeners or `.invalid` names.
