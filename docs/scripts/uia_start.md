# uia_start.py: the Settings window's UI Automation tree has the Start button (#1376)

`scripts/lab/uia_start.py` starts a lab Foxglove on a hidden desktop (`quiet-launch.ps1`, a temp `FOXGLOVE_CONFIG_DIR`, a hard time limit), has `uia_tree.ps1` select the Scenes page through UI Automation (no mouse, no keys) and checks the tree. No window, focus change or tray icon reaches the user's desktop. A lab Foxglove opens no window on its own (#1528), so the case asks for its windows on that hidden desktop (`FOXGLOVE_LAB_REAL_WINDOWS=1` in the test app's environment; On-call sets nothing), and never for the tray icon. It is the live counterpart of the unit test `the_scenes_page_has_an_effect_group_a_start_button_and_a_live_region` (`app/src/foxglove/a11y_tree_tests.rs`).

## How to run (On-call)

```
$env:FOXGLOVE_APP_OK = '1'; python scripts/lab/uia_start.py --app <foxglove.exe>
```

Run `scripts/ops/game-check.ps1` first. Exit 0 PASS, 1 FAIL, 2 BLOCKED; the last line is `RESULT ...`. The user's own Foxglove must not be running: `quiet-launch.ps1` refuses (BLOCKED, with its words) and the case never stops it. Stop it yourself first and start it again after (`FOXGLOVE_CONFIG_DIR` is the lab's, never the user's).

| Flag | Default | Description |
|---|---|---|
| `--app PATH` | required | the Foxglove build under test. |
| `--seconds N` | 150 | the lab Foxglove's hard limit, 60..600 (also the cleanup if the case is killed). |
| `--keep-tree FILE` | none | copy the last dumped tree (JSON) there. |
| `--case NAME` | `start` | `start`, `radios` or `notice` (below). |

## Checks

| Check | PASS when |
|---|---|
| the tree is not empty | at least 10 nodes under the `Foxglove` window |
| the Scenes page is open | sidebar `Button` "Scenes" is on |
| the Start button | a `Button` named `Start` |
| the Effect group | a `Group` named `Effect` (AccessKit's radio group) |
| the live region | a node whose UIA LiveSetting is polite. FAIL when LiveSetting was read on every node and none is polite; BLOCKED, not FAIL, when no polite node is found and LiveSetting was not read on some or all nodes (then Narrator is the proof) |

If the Scenes page cannot be opened (`-Page Scenes` finds no sidebar entry), the case reads the window as it is: the tree and the live region are checked, Start and Effect are BLOCKED and the missing page is printed.

Waits: one deadline. The first UI Automation read turns the accessibility tree on in that process, so `uia_tree.ps1` is tried up to 4 times, 4 s apart, each bounded by its own `-TimeoutSec` (there is no "window drawn" event to wait on).

Window-free tests: `python -m unittest scripts/test_uia_start.py` (run by `scripts/check.ps1`). `uia_tree.ps1` gives each node a `liveSetting` field (UIA LiveSetting: 0 off, 1 polite, 2 assertive; `null` when not read, never a guess) for the live check; its `-SelfTest` covers it.

LiveSetting is read through COM UI Automation (`CUIAutomation`, property 30135), because the .NET UI Automation client the script walks the tree with does not know that property: the first run on 11/25 was BLOCKED with every node `null` for that reason. The COM read lists the window's elements once and each dumped node takes its value by its UIA runtime id. If the COM read fails, `uia_tree.ps1` prints `LiveSetting not read (COM UI Automation): ...` and every node says `null`. `uia_tree.ps1 -LiveProbe` reads the property once on the desktop's root element (no Foxglove, no window, read only) and says whether this PC can read it.

## `--case radios` (#1085, #1095)

Opens the App page and checks the tree: a `Group` named `Window theme` holds `RadioButton`s `Dark`, `Light`, `System`; UIA PositionInSet and SizeOfSet place them 1, 2 and 3 of 3; exactly one is on. BLOCKED when the page cannot be opened or the places were not read. Arrows, Home, End, wrapping and Tab are covered window-free in `app/src/foxglove/theme.rs`. By hand: the Lights keyboard card and the tray panel's rows following the arrows on the real keyboard, and NVDA browse mode.

## `--case notice` (#1376)

Lab builds only (any other exe is BLOCKED before anything starts). Opens the Scenes page, then `uia_events.ps1` on the lab desktop subscribes to the live-region events, presses `Start` once (UIA Invoke) and listens for 15 s.

| Check | PASS when |
|---|---|
| Start is pressed | the press went through |
| a live-region event arrives | at least one event with a name (none: BLOCKED) |
| the Start notice is announced once | exactly one event starts `Scene started: ` or `Screen glow did not start` |
| no text is announced twice | no two events carry the same name |

## What `uia_events.ps1` counts

`scripts/lab/uia_events.ps1` attaches to a running Foxglove or Hideout on a hidden lab desktop (only a quiet-launch `ql-` desktop; it refuses any other), subscribes to `UIA_LiveRegionChangedEventId` for at most 300 s, optionally presses named elements, and counts the events' names (`-Count 'N=regex'`, `-Once`). Nothing is polled. A hard time limit starts before the first UI Automation call, and a press that would come after the listening time is refused. It counts what the program told UI Automation, not what a screen reader spoke. `-SelfTest` covers the parsing and counting without a window (run by `scripts/check.ps1`).

## Human-only row

- **Narrator reads the Start button on the Scenes page.** Human only (a screen reader speaks; no agent can hear it): Narrator on (Win+Ctrl+Enter), Settings > Scenes, Tab to Start; it says "Start, button". Also hear that a notice is read once (live region).
