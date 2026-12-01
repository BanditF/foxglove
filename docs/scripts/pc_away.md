# pc_away.py — the sitting's batch P without the user

`scripts/lab/pc_away.py` runs the sitting's batch P (#609, #604, PR #651) with the user absent: the PC asleep and awake, Foxglove quit, and the keyboard going dark on its own, with no real display-off (on this PC that starts Modern Standby, so the probes that did it are retired, #651). The build under test runs on a temp `FOXGLOVE_CONFIG_DIR` with the away test hook (`FOXGLOVE_AWAY_OVERRIDE`): a watched file stands in for Windows' display notification, so everything after the edge is the app's real path (`pc_state.rs` telling the left half, which tells the right). The keyboard is read with `foxglove-lab`: `rgb-watch` (each D7 83 event: both halves' lit, wanted, idle) and `pc-state` (D7 11 read: held, reason). It checks that on connect the app says awake and holds the lease (PA1), that display off/on edges turn both halves dark/lit within `--edge-s` and the right half's art moves (PA2), that a lock alone tells the keyboard nothing while an unlock wakes it, that the last PC state before the quit is awake (PA3), that after the quit the keyboard goes dark within `--dark-within-s` as the lease ends (PA4), and that the user's Foxglove runs again (P6).

However the run ends, the test app is stopped, the user's Foxglove is started again and an underglow the run turned on is put back. Each is tried even when another failed; a failed one is a FAIL whose line says the way back (Task Manager, the Start menu, or Foxglove's Lights page with the reading from before the run).

## When a step is BLOCKED

The dark and lit checks pass or fail only when the run can test them. They mean something with the keyboard on its own effect (`LIGHTS_OWNER` 0), so the owner is read again at each of them. While a LampArray has the lights (1 or 2, the PC over USB or Bluetooth) they are BLOCKED: the run opens no lights, so its test app cannot hold the LampArray, and the keyboard keeps drawing a computer's frames while away. The line says what to do next.

- **P2** (dark at display off) is also BLOCKED when a half was dark before the edge. A dark first seen too late stays a FAIL.
- **P3** (lit again): a half dark after "display on" is a FAIL, also when P2 proved nothing. Lit halves that P2 never proved dark are BLOCKED, and the right's art is then not checked.
- **The lock alone**: a told line, or a half dark before or during it, is a FAIL. It is BLOCKED when P2 proved no dark.
- **P4** (after the quit, while the hold is on): the first read is held with reason 0, no half goes dark, and both are seen lit. A dark followed by a failed `pc-state` read still counts.
- **A right half on its battery** never takes the hold, so it goes dark about 30 s after the last wake. A dark of the right half alone, while held or at the lock, is a FAIL only when `foxglove-lab usb` sees the right half on USB; otherwise it is BLOCKED, and the line says to plug it into the PC.
- P2, P3 and the lock pass only when the owner was read again at that step.
- **P5, the hold has ended**: `pc-state` says not held, or reason 4. BLOCKED when a key or the mouse was used.
- **P5, both halves dark**: read after the hold ended and again 30 s later. Lit then is a FAIL, whatever blinked before, and so is a dark while held. A half already dark before the quit is BLOCKED. Owner 3 (the host link) more than 30 s after the quit is a FAIL, since its frames time out.
- A keyboard that stops answering after the quit is a FAIL, and the line says so; when only the right half was not read, the line names it.

## How to run

```
FOXGLOVE_APP_OK=1 python scripts/lab/pc_away.py --app app/target/lab/release/foxglove.exe [--lab <foxglove-lab.exe>] [--history]
```

Needs both halves on firmware with PC_STATE (HELLO bit 26) and the left on USB. It launches the app (`FOXGLOVE_APP_OK=1`, On-call), requires the user to be idle, and the keyboard must stay untouched about 13 minutes (the user away 2 min first; a key pressed meanwhile makes the dark step BLOCKED, not FAIL).

## Flags

| Flag | Default | Description |
|---|---|---|
| `--app` (required) | — | Path to the lab build of the Foxglove app (see [labkit](labkit.md)). |
| `--lab` | `<TARGET>/release/foxglove-lab.exe` | Path to `foxglove-lab.exe`. |
| `--edge-s <seconds>` | 2.0 | Dark or lit within this after the edge. |
| `--dark-within-s <seconds>` | 700 | After the quit, dark within this. |
| `--segment-s <seconds>` | 120 | The `rgb-watch` segments between `pc-state` reads. |
| `--history` | off | Also read the user's foxglove.log for real display edges. |

## Exit codes

| Code | Meaning |
|---|---|
| 0 | PASS |
| 1 | FAIL |
| 2 | BLOCKED (for example, a key was pressed during the dark step, or a LampArray had the lights) |

## Files read and written

- **Read:** `foxglove-lab` `usb`, `status`, `rgb-watch`, `pc-state`, and `run` output; the test app's log in the temp config dir; `lab-reports/pc-away-right-<timestamp>/report.json` (the right-moves lab case); with `--history`, the user's own `foxglove.log` (the real display edges of normal nights, measured, never caused).
- **Written:** a temp `FOXGLOVE_CONFIG_DIR` and the `away.txt` hook file next to it (written `display off` / `display on` / `locked` / `unlocked` to drive the edges); `lab-reports/pc-away-right-<timestamp>.toml` (the right-moves lab suite) and its output directory. If both halves' underglow was off by the user's choice, it is read first and printed with how to put it back (a killed run leaves that on record), turned on through the API for the run and put back at the end (through a second short run of the test app); when it can't be read, it is left as it is and the run ends BLOCKED.

## Example

```
FOXGLOVE_APP_OK=1 python scripts/lab/pc_away.py --app "C:\foxglove\foxglove.exe" --history
```

That prints the last 5 real display edges from the user's `foxglove.log`, then runs PA1 through the dark step and the restart check, and exits 0 (PASS), 1 (FAIL), or 2 (BLOCKED).
