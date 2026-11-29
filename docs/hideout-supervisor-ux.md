# Hideout supervisor: what the user sees (UX plan)

Issue #966 (H2.5, light supervisor), UX gate step. The supervisor restarts, stops and takes back
modules (contract §7.7, §7.9); this plan is the crash bar and the module states it causes, and
where each shows. Clean-room: written from [hideout-contract.md](hideout-contract.md) §7.7–7.10,
[hideout-tabs-ux.md](hideout-tabs-ux.md) and public docs; no code under `app/` was read.

Mockups (Python + Pillow, [`design/mockups/hideout_supervisor_mockups.py`](design/mockups/hideout_supervisor_mockups.py),
the tab mockups' helpers and `hideout-shell` DARK tokens; the script fails under 4.5:1, lowest 5.4:1):
- `C:\Users\fuchs\splitkeeb\review\hideout-supervisor\ux-supervisor-proposed-states.png`: sidebar
  marks, the crash bar, the stopped card, tray menu and icon, the notification, the rollback note
- `C:\Users\fuchs\splitkeeb\review\hideout-supervisor\ux-supervisor-proposed-safe-mode.png`: the
  safe-mode window and the two steps of finding the module that breaks Hideout

## Research

- **Reuse:** the §7.8 state list and its words (one list for panel header, Apps page and tray),
  the tab strip's marks and stopped card (hideout-tabs-ux.md: orange ring, red warning mark,
  greyed last page), `state_words` from #956 for the plain names, `hub.notify`'s notification path,
  the tray status line (§2, root cause only). Nothing new is invented where §7.8 has a word.
- **Emulate:**
  - **Chrome's "Aw, Snap!" / crashed tab:** the page stays where it was, says what happened in one
    line and offers one main button (Reload = Start again).
  - **VS Code's extension host:** "Extension host terminated unexpectedly 3 times within the last
    5 minutes" and it stops restarting after a bound; a notification with one action. Our crash
    bar is its in-page, quieter twin.
  - **systemd `Restart=` with `StartLimitBurst`:** restart with backoff, then give up and say so;
    the user starts it again by hand, which resets the count.
  - **Windows Safe Mode / Firefox Troubleshoot Mode, `git bisect`:** start with nothing loaded,
    one banner to go back, halve to find the culprit, never change saved settings.
- **Not taken:** a modal on crash (interrupts a game), a countdown in the tray (noise), automatic
  "Start with default settings" (loses settings without asking).

## Scope

In: Hideout's own window, tray and notifications (`docs/scope.md`: one place to see the keyboard,
lights and screens and know they work). Every module and outside tool gets the same states; nothing
is per module. Out: per-module health views (modules own those), resource caps the user can set,
log viewers beyond Open log, any wording inside a module's own page.

## States: where and what

Surfaces: **S** sidebar module list, **T** its tab (#953), **P** the page area (crash bar or card),
**M** the Apps page row, **Tr** tray (icon, status line, menu), **N** notification.

| State (§7.8 id) | S and T | P | M | Tr | N |
|---|---|---|---|---|---|
| Running (`running`) | nothing | the page | "On" | nothing | — |
| Starting (`starting`) | orange ring | cached page, header "Starting…" | "Starting…" | nothing | — |
| Crashed, restarting (`restarting`) | orange ring; tooltip "Restarting, try 3 of 5" (once per crash; the countdown is the bar's) | **crash bar** (below) over the greyed last page | "Restarting in 4 s, try 3 of 5" | nothing | — |
| Stopped after 5 crashes (`crash-stopped`) | red warning mark | **stopped card** (below) over the greyed last page | "Stopped after 5 crashes" + **Start again** | red dot on the icon; menu line "Art stopped" / "Open Art to start it again" | once per module per sign-in |
| Updating (`updating`) | orange ring; tooltip "Updating…" | header line "Updating… Your place on this page is kept." | "Updating…" | nothing | — |
| Off (`off`) | muted label, no mark | "Off" + **Turn on** | "Off" + Turn on | nothing | — |
| Needs a newer Hideout (`needs-hub`) | red warning mark | card "Needs a newer Hideout" + **Update Hideout**, Go back to <previous> | same words + Update Hideout | red dot; menu line "Art needs a newer Hideout" | once, at the update that caused it |
| Withdrawn (`revoked`, #1026) | red warning mark | withdrawn card, see [hideout-revoked-ux.md](hideout-revoked-ux.md) | "Withdrawn · <version>" + **Check for updates** | red dot; menu line "Art was withdrawn" | once per withdrawn version |
| Safe mode (§7.10) | only Apps and Settings in the sidebar | banner (below) on the Apps page | each enabled module "On · not started in safe mode" | amber dot; tooltip "Hideout · safe mode"; menu item **Start normally** | once at start |

Rules shared by all rows:
- **One mark per entry**, the tabs doc's precedence: stopped mark > ring > nothing. The red mark
  always has its words next to it (tooltip, accessible name: "Art, stopped after 5 crashes").
- **Root cause once** (§7.8): a module waiting on a stopped one shows "Waiting for Art" with
  **Go to Art**, never its own crash bar; the tray names only Art.
- **Tray quiet rule:** the icon's dot is only for states that need the user (stopped, needs a
  newer Hideout, withdrawn, safe mode). Restarts, updates and starts never touch the tray.
- **Notifications** only for: stopped after 5 crashes, automatic rollback, needs a newer Hideout,
  safe mode. One per module per sign-in (§7.7). Never for a restart.

### The crash bar (restarting)

Amber bar at the top of the module's page and of its pop-out, only while `restarting`:

> **Art stopped unexpectedly. Restarting in 4 s, try 3 of 5.**
> Your place on this page is kept. · Open log

- The seconds are the §7.7 backoff step (1, 2, 4 … 60 s); the bar shows the deadline as a
  countdown, repainted once a second only while the page is visible, and never past 60 s.
- "try 3 of 5" counts crashes in the current ten-minute window (§7.7's crash bar).
- When the module is back the bar goes without a message. A crash caused by an oversized message
  (`rpc.frame-too-large`, v1.2) reads exactly the same; the id is only in the log.
- One link, **Open log**. No "Restart now": the backoff exists so a crashing module can't spin.

### The stopped card (crash-stopped)

> ⚠ **Stopped after 5 crashes**
> Art crashed 5 times in 10 minutes.
> **Start again** · Start with default settings · Go back to 0.4.2
> Copy diagnostics

### Recovery ladder (one action per step)

1. **Start again** (primary). The count starts fresh. If Art runs for ten minutes, done.
2. If it stops again in the same sign-in, the card returns with **Start with default settings**
   as the primary button and the line "Starting again didn't help last time." That renames the
   settings folder (`settings.bad-<time>`, §7.8) and starts Art.
3. If that stops too: **Go back to <previous>** is primary ("Art 0.4.2 worked before.").
   Hidden when there is no previous version.
4. Last: **Copy diagnostics** (state id, exit codes, error ids, log tail) and **Turn off Art**.

Each step is one click on the same card; the card never asks two things at once.

### Automatic rollback

When Art is stopped within ten minutes of an update, Hideout goes back by itself (§7.8) and says
so, on the page (dismissable note) and as the notification:

> **Went back to Art 0.4.2** / 0.5.0 crashed 5 times after the update. / **OK** · Open log

The update shows again in Modules as "Update available" with the line "0.5.0 crashed here before."

### Safe mode and finding the culprit

Banner on the Apps page, the only page that opens:

> **Safe mode**
> Hideout closed 3 times in 5 minutes, so no modules were started.
> **Start normally** · Find the module that breaks Hideout

- **Start normally** clears the flag and starts the enabled modules. One click.
- **Find the module that breaks Hideout** runs §7.10's halving across Hideout restarts: a round
  bar on Hideout's pages, one close counts a round, and the end offers **Turn off <Module>**.
  The full plan (rounds, results, stopping, tray, keyboard, wording) is
  [hideout-safe-mode-ux.md](hideout-safe-mode-ux.md) (#1033); it replaces the earlier
  always-on-top "Still broken?" window. The search never edits the saved list; only the last
  choice does.
- Turning a module off from the safe-mode Apps page is saved as usual.

### Held apps (#1517)

In safe mode an app that isn't on in the running search round is **held**: nothing starts it. A
button that would start it is hidden, and one muted line says why and names the way out. The
line is a plain label (not a live region, not red, not a tooltip), and no other button takes the
focus in the hidden one's place.

| Where | While held |
|---|---|
| Apps row | No Start again, Try again, Start with default settings or Go back; the line under the row. A failed apply or save reads shorter: "Couldn't restart to apply your change." / "Your change couldn't be saved." |
| App page cards | The same buttons are hidden and the line shows. Open log, Copy diagnostics, Update Hideout, Check for updates and Turn off stay. A quarantined app's panels are kept |
| App page, idle app | The line at the top: opening it starts nothing. The same line when the app has shown no page and no card covers it, a failed install included |
| App tab | "Not running", never "Starting", for an app that has shown no page or was caught while starting |
| Allow dialog | **Allow**, never "Allow and start". A copy open on its own is not closed |
| First run header | No "and starts when you do" |
| Hand-over note | Not shown; it returns when the hold lifts |
| Done card | The app is turned on or stopped and won't start while safe mode is on; never "starting" |
| Tray | Status line "<Module> stopped · Safe mode is on"; tile "Not running" / "Safe mode is on", start-at-enable apps included. The crash notification's Start again opens the app's page |

### Hub restart and adoption

Taking modules back after the hub restarts (§7.9) shows nothing: no crash bar, no count, no
notification. Pages draw from the panel cache with "Starting…" until each module answers. A module
not back within the 30-second grace period is started fresh and reads "Starting…".

Two cases do say something, on the app's row on the Apps page (#1534). Lines are in the attention
colour, and the words carry the meaning.

| Case | Row line | Button | Said once |
|---|---|---|---|
| Ended because Hideout couldn't take it back, running again | "On · Restarted at <time>: Hideout couldn't reconnect to it" | as for a running app | "<App> restarted. Hideout couldn't reconnect to it." |
| An earlier copy couldn't be checked, app on | "Not started · Couldn't check an earlier copy. Restart your PC to end it." | Try again | "<App> not started. Couldn't check an earlier copy. Restart your PC to end it." |
| An earlier copy couldn't be ended, app on | "Not started · Couldn't end an earlier copy. Restart your PC to end it." | Try again | "<App> not started. Couldn't end an earlier copy. Restart your PC to end it." |
| Either, app off | "Off · An earlier copy may still be running. Restart your PC to end it." | Turn on | nothing |
| Looking again | "Checking for an earlier copy…" | Try again, disabled | nothing |

- Where looking again can't succeed while the copy runs (Hideout can't tell that it is the
  recorded one), the way out is the same restart. No line says to close the app: an app may have
  no window, and a name such as OBS reads as the outside program. Hideout never ends such a copy.
- **Try again** looks once more: a copy that is gone lets the app start; one now positively
  identified is ended first; otherwise the same row returns. Nothing retries by itself, and no
  second copy starts meanwhile.
- The row and the button keep their place, and the focus, while Hideout looks. Safe mode holds
  the button like any other (see Held apps).
- Permissions that the app could use on its own then say "Couldn't check", never that they are
  limited (§7.9).

## Never shown

State ids (`crash-stopped`), error ids (`rpc.frame-too-large`, `rpc.*`), exit codes, pids, exe
hashes, Job Object or AppContainer words, backoff tables, "initialize". They go to Copy
diagnostics and the module's log only. A failed pid or exe-hash check at `initialize` (#959) shows
as `install-failed`: "Couldn't start Art" / "Its files don't match what was installed." /
**Try again** · Open log.

## Wording

| Where | Text |
|---|---|
| Crash bar | "<Module> stopped unexpectedly. Restarting in <n> s, try <t> of 5." / "Your place on this page is kept." / Open log |
| Stopped card | "Stopped after 5 crashes" / "<Module> crashed 5 times in 10 minutes." |
| Ladder lines | "Starting again didn't help last time." / "<Module> <version> worked before." |
| Tray menu | "<Module> stopped" / "Open <Module> to start it again" |
| Notification | "<Module> stopped" / "It crashed 5 times in 10 minutes." / Start again · Open <Module> |
| Rollback | "Went back to <Module> <old>" / "<new> crashed 5 times after the update." |
| Safe mode | "Safe mode" / "Hideout closed 3 times in 5 minutes, so no modules were started." (the closes set it) or "Safe mode is on, so no modules were started." (set by hand) |
| Needs hub | "Needs a newer Hideout" / Update Hideout |
| Held, a start hidden | "Safe mode is on, so it won't start. To start it, first press Start normally on the Apps page." |
| Held, only Go back hidden | "Safe mode is on, so Hideout can't go back yet. First press Start normally on the Apps page." |

While the search bar offers Stop finding, both held lines say "press Stop finding, then Start
normally" instead.

#956's banner said "Stopped after repeated crashes"; this plan uses §7.8's "Stopped after 5
crashes" everywhere (state_words should change to match, or both to the other; see question 3).

## Keyboard and screen reader

- The crash bar is a polite live region, announced once per crash ("Art stopped unexpectedly,
  restarting"), not every second. The countdown is not announced.
- The stopped card's primary button takes focus when the user opens the page; Esc does nothing.
- Finding the module: see hideout-safe-mode-ux.md (Enter = primary, Esc does nothing).

## Hand-off to app-engineer (H2.5)

Acceptance: each table row is reachable in the lab (kill a module: ring + crash bar with 1, 2, 4,
8 s; five kills: card, tray dot, one notification; Start again resets; hub kill: no bar, modules
back); no id from "Never shown" appears in any drawn string (a string test over `state_words` and
the bar's formatter); countdown repaint stops when the page is hidden.

## Open questions for the user (via the Hub)

1. Notification for "stopped": **Start again + Open <Module>** buttons / Open only (one click to
   the card, which has the ladder).
2. Crash bar colour: **amber, quiet** / red like the stopped card.
3. Stopped wording: **"Stopped after 5 crashes"** (§7.8, tabs doc) / "Stopped after repeated
   crashes" (#956's banner).

Open for the contract owner (not the user): what a clean exit (code 0, §7.7 "a stop, not a crash")
looks like while the module is still on; §7.8 has no state for it. Proposal: treat it as `starting`
on next activation and show nothing until then.
