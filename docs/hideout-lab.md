# Hideout lab hub: loading the first-party plugins (#1001)

A lab hub can't install the first-party plugins (`org.foxglove.*`, family `foxglove`) the normal
way: they need a signed catalog entry, and developer-mode sideload refuses first-party ids
(`trust.sideload-scope`, contract §12.6). Renaming them to `lab.foxglove.*` doesn't help and
isn't needed. **Lab mode** loads them as they ship, only in a lab hub.

## What lab mode does

- It is on only with `HIDEOUT_LAB=1` (or `hideout.exe --lab`) **and** `HIDEOUT_CONFIG_DIR` set
  to the hub's folder, and that folder is not `%LOCALAPPDATA%\Hideout` or `%APPDATA%\Hideout` or
  anything inside them. Otherwise `hideout.log` says
  `lab: lab mode refused: <why>; no lab modules loaded` and the hub runs as a normal hub.
  `HIDEOUT_HOME` alone is not enough.
- The installed Hideout ignores all of this: it is built with `--no-default-features`, without the
  `lab-switches` cargo feature (on by default), so `HIDEOUT_LAB`, `--lab`, `HIDEOUT_CONFIG_DIR`,
  `HIDEOUT_HOME`, `HIDEOUT_DEV_MODE` and `HIDEOUT_DEV_UNSIGNED` change nothing there, and
  `hideout.log` gets one line naming any that is set (`this build ignores lab, developer and
  home-folder switches; set but ignored: <names>`; names only, never values). Lab builds
  (`cargo build -p hideout`, debug or `--release`) keep the feature. The feature is forwarded
  through `hideout-registry`, `-router`, `-services`, `-supervisor` and `-shell`; the installer
  build (`scripts/build-hideout-installer.ps1`) leaves it out and `scripts/check.ps1` fails if
  any of them has it on in that build. `HIDEOUT_LAB_TOOL_ASK` (below) is read only when lab mode
  is on, so the installed build never reads it either. `scripts/check_hub_env.py` (run with the
  python tests) fails when hub code reads the environment outside the feature gate at a place it
  doesn't list, or names a `HIDEOUT_*` switch the installed build doesn't log as ignored.
- When it's on, `hideout.log` says `lab: lab mode on; loading lab modules from <config>\lab-modules`,
  then one `lab:` line per folder: `<id>: loaded from …` or `…: not loaded: <why>`.
- Each `<config>\lab-modules\<id>\` whose manifest (`module.toml`, else `plugin.toml`) has that
  `id` joins the registry **in memory only**, as source `lab`:
  - its files are hashed when the hub reads the registry, and checked again before each launch:
    a file changed in between stops the launch (`trust.files`);
  - its permissions are granted as for a developer-mode sideload (`Source::Sideload`), never as
    a first-party catalog module, so never-list items are left out (§6.6);
  - it is enabled unless the lab's `hideout.toml` has `[modules.<id>] enabled = false`;
  - an id that is installed for real (in `inventory.json`) keeps the installed one.

## What it does not change

- **Trust.** No root, catalog, anchor or `seen` is read or written for a lab module. Lab
  entries are never written to `inventory.json`, and one written there by hand is dropped when
  the registry opens. A real install of the same id never inherits a lab entry's grants.
  Developer-mode sideload still refuses first-party ids, in lab mode too.
- **The launch check.** The supervisor starts the exe from the lab folder in its own Job Object
  and records its pid and exe hash. A module on the router pipe is still checked at
  `initialize` (token, pid, exe hash, §7.5). A bridged stdio plugin (all five first-party ones)
  is the child the supervisor spawned on its own stdin and stdout, so its identity is the bridge
  (§8.2).
- **The user's hub.** Lab mode is refused on the default folder, so the user's Hideout never
  loads `lab-modules`.

## A withdrawn version in the lab (#1026)

### Fake discovery source (G1)

In lab mode the Found card and the hand-over peer check read `<config>\lab-discover.json`
instead of the user's real `HKCU` and environment, so an agent can press **Add** safely:

```json
{"registry": {"Software\Hideout\Modules\org.example.art": {"Path": "C:\lab\art"}},
 "env": {"LOCALAPPDATA": "C:\lab\local"}}
```

Keys and names match case-insensitively. A missing file means nothing is found; a broken one is
logged and also finds nothing, it never falls back to the real registry. Files named by the
records are still read from disk, read-only, so point them at folders under the lab folder.
Never read outside lab mode (lab mode refuses the user's own hub folder).

Lab modules have no catalog, so a catalog can't revoke one. Instead a lab hub reads
`<config>\lab-withdrawn.json` (lab mode only, never in the user's hub):

```json
{ "org.foxglove.focus-timer": { "version": "0.1.0", "reason": "Please update to 0.1.1." } }
```

A lab module whose loaded version it names reads as withdrawn by its publisher (contract §7.8
`revoked`, v1.9): the hub ends its leases with `"revoked"`, publishes `module.<id>.revoked`,
stops it and shows the withdrawn card, the red marks, the tile and the tray line, with one
notification per version (remembered in `<config>\run\withdrawn-notified.json`; delete that
file to see the notification again). `hideout.log` says `lab: <id>: <version> reads as withdrawn
(lab-withdrawn.json)`. **Check for updates** in a lab hub reads the file again: still named, it
says "No new version yet"; taken out of the file (or the version changed), the module starts
again. A normal hub has no catalog fetch yet, so its Check for updates says "Couldn't check".

## A module that needs a newer Hideout (#1096)

A lab module whose `module.toml` asks for a newer hub than this one serves (`hub = "1.9"` while
the hub serves 1.2) is listed, not dropped: only its head is read (`id`, `name`, `version`,
`hub`; nothing else in the file, so new keys are fine), it joins the lab inventory with no
grants, and the supervisor reads it as `needs-hub` (contract §7.8) and never starts it.
`hideout.log` says `lab: <id>: listed from <folder>, needs hub 1.9 (this hub serves 1.2); not
started`. The Apps page row reads Needs a newer Hideout with Update Hideout, and the tray
menu names it. It has no page or tab: a module's page comes from the panels it registers, and
it never runs. Installed (sideloaded or catalog) modules read the same at hub start when their
installed manifest asks for a newer hub (the hub went back a version); installing such a version
is still refused (`manifest.hub`, install step 6), so the version that runs stays.

## Pipe names: one set per hub folder (#1010)

A lab hub and the user's hub can run side by side: every pipe and kernel object a hub names
carries its folder (contract §8.2). The default folder keeps the old names; any other folder
adds `<suffix>`, a `.` and 16 hex digits hashed from the folder's canonical path, the same for
every spelling of that folder.

| What | Default folder | Lab folder |
|---|---|---|
| Router pipe | `\\.\pipe\hideout-<user>` | `\\.\pipe\hideout-<user><suffix>` |
| Alias | `\\.\pipe\foxglove-<user>` | `\\.\pipe\foxglove-<user><suffix>` |
| Capture (#1008) | not served | `\\.\pipe\hideout-capture-<user><suffix>` |
| Lab control (#1014) | not served | `\\.\pipe\hideout-lab-<user><suffix>` |
| Module jobs | `Local\hideout-job-<user>-<id>-<n>` | `Local\hideout-job-<user><suffix>-<id>-<n>` |

- Modules the lab hub starts get its own pipe in `HIDEOUT_PIPE`, so they connect to the lab hub,
  never the user's. The SDKs' `connect_env` (Rust and Python) opens exactly that name.
- `hideout.log` says the name: `router: serving \\.\pipe\hideout-<user><suffix>`.
- The `hideout.exe --capture` client works the name out from `HIDEOUT_CONFIG_DIR` itself; run
  it with the same `HIDEOUT_CONFIG_DIR` as the lab hub.
- An outside tool for the lab hub (for example `foxglove-cli` with `FOXGLOVE_PIPE`) takes the
  name from the log line. The hub's alias carries the hub folder's suffix; a lab Foxglove's own
  default name carries its settings folder's ("Three lanes" below).
- A lab hub's Foxglove hand-over probes the lab alias (`foxglove-<user><suffix>`), not the
  user's real Foxglove pipe (G2). A lab Foxglove copy serves that name when started with
  `FOXGLOVE_PIPE=\\.\pipe\foxglove-<user><suffix>`; the app takes only that suffixed form and
  ignores any other value. Set it only for a lab copy: a persistent value moves a real Foxglove off its normal pipe. `scripts/lab/fake_pipe_server.py <that name>` stands in for a copy
  that accepts and drops (check B3).
- Saved secrets are per folder too (#1496, contract §7.4): a lab hub's are
  `Hideout<suffix>/...` in Credential Manager, never the user's hub's `Hideout/...`. A new lab
  folder starts with none. The same holds for a developer hub whose default folder is another
  one because `LOCALAPPDATA` was redirected.
- `HIDEOUT_CONFIG_DIR` set to `%LOCALAPPDATA%\Hideout` is the user's hub, not a lab hub: same
  names, and lab mode stays refused.

## Also fixed in #1001: bridged plugins were ended every 30 s

The contract lets a bridged plugin skip `module.ready` (§8.2), and the Foxglove plugins speak
the v1 wire and never send it. The router never told the supervisor they were ready, so the
30 s ready timer (§7.5) ended every bridged plugin as a crash (`ended with 1`, restarted with
backoff). Renaming the ids had nothing to do with it. The bridge now reports `module.ready` for
a bridged plugin once its `initialize` is answered. The bridge also used to throw away a
bridged plugin's stderr, so `logs\<id>.log` stayed empty. It now goes to that log, as for any
module (§7.7).

## Also fixed in #1013: three bugs from the first lab run

- **A page button on a bridged plugin timed out** ("action pause: timeout"). The hub sends
  `action.invoke`, a call; the plugin SDK knew only Foxglove's `action.invoked` notification, so
  the call was never answered and the action never reached the plugin. The SDK now queues the
  action and answers the call itself, at once.
- **A module's own channel was refused** ("Room map has no channel called map"). Only the grant
  `channel.offer:<name>` let a module offer a channel, and nothing turned the manifest's
  `provides = ["channel:<name>"]` into one, so `module.register` refused `map`. The manifest's
  declaration now offers it (§8.4); a module with a catalog entry is still held to the catalog.
- **The crash bar and stopped card said the module id.** The hub's panel feed knows only the id;
  the panel host now names a module's panels by its manifest's `name`, as the toast does.

## First-run flow on a hidden desktop (`hideout_ux_run.py`)

`scripts/lab/hideout_ux_run.py --app <hideout.exe> --probe <hideout-ac-probe.exe> --lab <scratch folder>`
(`FOXGLOVE_APP_OK=1`, game-check first) seeds a fixture app that says hello, starts the lab hub on its
own `ql-*` desktop, and checks: the Found card, "No apps yet" (never "0 apps"), Add opens the dialog,
window close = Not now, Esc = Not now, tray-model `Open Hideout`, the Allow label, Allow starting the app
("1 app is running", "Vulpes is running." with Hide and Later, if you want) and a real UI Automation read
(every focusable node named, window title `Hideout (lab) · Apps`). It leaves no process behind: the hub
is quit through its tray first, the desktop's teardown is only the fallback.

The fixture (`hello_fixture`) is what a Found card needs: product id `vulpes` (`products.json`), the
record under `Software\Vulpes\Installer` with `App`, `Exe` (an image named `venv\Scripts\arete.exe`),
`Version` (must equal what the program says in `module.ready`, here `hideout-ac-probe.exe`: 0.1.0) and
`Manifest` (`module.toml` with `@EXE@` and `@VERSION@`, `kind = "adopted"`, `family = "vulpes"`). Seed
files are UTF-8 without a BOM. `uia_tree.ps1 -ProcessName hideout -Title "Hideout (lab) · Apps"` reads
the window (the title is matched exactly). Slow verbs (`update-ready` and friends) take ~30 s: `Hub.do`
waits up to 90 s for them.

The same run also checks D1 (the dialog opens with Not now focused) and C3/C4 (More actions, Remove
from Hideout…, the question names the app and Cancel is focused and keeps it, Remove drops the row, the
tray line and the process).

### PC sensors flow (`--only s1`)

`hideout_ux_run.py --only s1 --app <hideout.exe> --sensors <sensors.exe> --lab <empty folder>` runs the
demo's PC sensors path. It copies the hub exe to `<lab>\hub` and places `sensors.exe` and
`crates/sensors/module.toml` in `<lab>\hub\apps\sensors` (what `scripts/ops/demo-up.ps1 -SensorsExe` does
next to a build); the lab's config dir is `<lab>\cfg` and must stay outside the hub's exe folder (a
service file below the hub's own folder is refused). A lab hub reads that `apps` folder through the same
read-only code as a real one (`LabMachine` hands `hub_exe_dir` and `sub_folders` to the real machine).
Checks: Found card "Add PC sensors", the dialog in plain words (no raw permission ids), Allow starts it
("1 app is running"), the page shows Processor and Graphics card temperature as numbers (never 0; a missing
value reads "Not reported"), and, after the placed file's version changes, **Add an app…** offers
"Update in Hideout" (the list looks at the folders again only when that box opens or the held apps change). Then it clicks Update in Hideout: the running app is stopped, the Allow dialog opens, and after Allow
the app runs again as a new process with no second Update offered (#1455).

### The flows (`--only`)

| `--only` | Needs | Fixture | Config dir |
|---|---|---|---|
| `first-run` (default) | `--probe <hideout-ac-probe.exe>` | `hello_fixture` (above) | `<lab>` |
| `s1` | `--sensors <sensors.exe>` | hub copy in `<lab>\hub`, PC sensors in `<lab>\hub\apps\sensors` | `<lab>\cfg` |
| `keep` | `--sensors` | as `s1` | `<lab>\cfg` |
| `keep-sens` | `--sensors` | as `s1`, with `net` added to the placed `module.toml` | `<lab>\cfg` |
| `tools` | `--cli <foxglove-cli.exe>` | hub copy in `<lab>\hub`, the tool in `<lab>\tools\a` | `<lab>\cfg` |

Every flow needs `--app <hideout.exe>` (a lab build, with `lab-switches`) and `--lab <folder>`: an
existing, **empty** scratch folder (a folder with anything in it is BLOCKED). `--seconds` is the
hidden hub's hard time limit (default 300). Captures go to `shots` next to the lab folder.

### An outside tool asks (`--only tools --cli`, #1471, #1470)

A lab hub normally keeps the lab approver for outside tools: everything not sensitive is granted
without asking (`hideout.log`: `lab: outside tools keep the lab approver: …`), so the dialog an
installed hub shows never opens. **`HIDEOUT_LAB_TOOL_ASK=1`** switches a lab hub to the installed
hub's rule: an outside tool gets the free set and the rest waits for Allow (`hideout.log`:
`lab: HIDEOUT_LAB_TOOL_ASK=1; outside tools get the free set and ask for the rest`). It is read
only when lab mode is on; the run sets it itself for this flow and for no other.

The run starts `foxglove-cli.exe profile` windowless with `FOXGLOVE_PIPE` set to the lab alias
(`\\.\pipe\foxglove-<user><suffix>`, worked out from the log's `router: serving` line), so the
tool can reach only the lab hub. Checks:

- T0: the log names the pipe. T1: a first run puts "A program outside Hideout asks for…" on the
  Apps page. T2: Review… opens "Allow a program outside Hideout?" naming the program file.
- T3: the window's close button dismisses it and allows nothing. T4: Not now is not remembered,
  the same file asks again (BLOCKED, not FAIL, when the dialog didn't open again: the harness).
- T5: Allow (armed after 1 s) closes the dialog and the ask. T6: a second run of the same file
  does not ask.
- T7: a copy of the file in another folder (`<lab>\tools\b`) asks: the Allow is per program file.
- F1 to F5: the Apps page lists "Programs outside Hideout, 2 programs"; Forget asks nothing,
  leaves the other program, and the forgotten file asks again at its next run.
- T8: the allowed file with other bytes (16 bytes appended in place) asks again.

### Keep my OK after updates (`--only keep`, `--only keep-sens`, #1465)

Both add PC sensors, tick "Keep my OK after updates in this folder, except Sensitive and
keyboard" in the dialog, Allow, then change only the app file: the app's process is stopped and
a copy with 16 bytes appended is moved over the exe in one step (a changed `module.toml` is
another path: it voids the answer). Then **Add an app…** is opened so the page looks again.

| Check | `keep` | `keep-sens` |
|---|---|---|
| K0 | Found card offers Add PC sensors, Add opens the dialog (reported only when it fails) | same |
| K1 | ticking Keep asks for its own "I understand: any app…" | same |
| K2 | Allow with Keep starts the app ("1 app is running") | same |
| K3 | the Permissions line says "Your OK stayed, except Sensitive and keyboard" and the new build runs | not run |
| K4 | Keep is still on for the folder (Turn off keep my OK after updates), and no Review… is offered: nothing sensitive waits in this fixture | not run |
| K5 | no grant line for a sensor or the keyboard in `hideout.log` after the change | same |
| K6 | not run | before Allow the Sensitive item (`net`) is understood and ticked; after the change the row says "Sensitive items and the keyboard need your OK again. It runs without them until then.", the app runs without them, and Review… appears |

So K3 and K4 are what a plain kept update looks like, and K6 is the same update when the Allow
included a Sensitive item: the kept OK never carries it over. Captures: `K3-changed`,
`K6-kept-changed`. `keep-sens` skipping K3 and K4 is expected, not a gap in the run.

## Three lanes

What lab work may run at the same time on one PC:

| Lane | What runs | At once | What it may touch |
|---|---|---|---|
| A: gate | `scripts/check.ps1`, window-free tests | two (the build slots) | its own worktree and target folder |
| B: hidden desktop | a lab app or lab hub through `quiet-launch.ps1`, on its own settings folder, nothing real | two, beside the user's own app | its own folder, pipe, port and desktop |
| C: real desktop | anything that injects input, uses the real desktop's pixels, focus or tray, or drives the keyboard, sound or lights | one | the PC |

- **Own names per settings folder.** A Foxglove on another `FOXGLOVE_CONFIG_DIR` serves
  `\\.\pipe\foxglove-<user>.<16 hex of the folder>`, and its clients (`foxglove-cli`, the lab
  tool, apps it starts) started with the same folder work out the same name. `FOXGLOVE_PIPE`,
  as the lab harness sets it, still names it outright. The user's own folder, or none, keeps
  `foxglove-<user>`. Single instance is per folder too. A lab or test run whose settings name
  the default live-feed port (`8768`) listens on a free one and logs `live feed on 127.0.0.1:<port>`.
- **Lane B beside the user's app:** `quiet-launch.ps1 -OwnConfig` (docs/lab-quiet-launch.md), or
  a `labkit.App` that asks for nothing real: it stops nothing and marks itself as a lane
  (`Local\Foxglove.Lab.Lane.<pid>`), which lane C's runs leave running.
- **Lane C holds `Local\Foxglove.Lab.RealDesk`** while it uses the desk (`labkit.injecting`, a
  `labkit.App` with a real switch, `desktop.py` captures and probes, `plugin_actions.py`, and
  `foxglove-lab`'s keyboard verbs). The next one waits on the mutex, up to 30 minutes, then ends
  BLOCKED; a holder that was killed leaves it to the next. A run that had to wait runs
  `scripts/ops/game-check.ps1` again and refuses while a game runs. Processes the holder starts
  work in its turn (`scripts/lab/realdesk.py`).
- A lane C run that starts the user's kind of app (a real switch) still stops the user's
  Foxglove for the run and gives it back after, as before.

## On-call steps

Use a hub build from its own target dir and a lab folder outside `%LOCALAPPDATA%`. Never point
`HIDEOUT_CONFIG_DIR` at the user's hub. In PowerShell, from the checkout:

```powershell
$lab = 'C:\Users\you\splitkeeb\worktrees\_lab\hub-1001'   # any folder outside %LOCALAPPDATA%
$env:CARGO_TARGET_DIR = 'C:\Users\you\splitkeeb\worktrees\_targets\lab-1001'
cargo build -p hideout -p plugin-focus-timer -p plugin-mic-mute -p plugin-icue-mirror `
  -p plugin-openrgb-e131 -p plugin-broadcast-status
$bin = "$env:CARGO_TARGET_DIR\debug"
$plugins = @{
  'org.foxglove.focus-timer'      = @('plugin-focus-timer',      'focus-timer.exe')
  'org.foxglove.mic-mute'         = @('plugin-mic-mute',         'mic-mute.exe')
  'org.foxglove.icue'             = @('plugin-icue-mirror',      'icue-mirror.exe')
  'org.foxglove.openrgb'          = @('plugin-openrgb-e131',     'openrgb-e131.exe')
  'org.foxglove.broadcast-status' = @('plugin-broadcast-status', 'broadcast-status.exe')
}
foreach ($id in $plugins.Keys) {
  $crate, $exe = $plugins[$id]
  $dir = "$lab\lab-modules\$id"
  New-Item -ItemType Directory -Force $dir | Out-Null
  Copy-Item "crates\$crate\module.toml", "crates\$crate\plugin.toml" $dir
  Copy-Item "$bin\$exe" $dir
}
$env:HIDEOUT_CONFIG_DIR = $lab
& "$bin\hideout.exe" --lab
```

1. Remove the old renamed `lab.foxglove.*` copies from the lab's `modules\` and
   `inventory.json`, or start from a fresh lab folder.
2. Check `"$lab\logs\hideout.log"`: `lab: lab mode on`, five `lab: org.foxglove.… loaded` lines,
   then `supervisor: started org.foxglove.… (pid …)` for each.
3. Wait more than 30 s. No `supervisor: org.foxglove.… ended with 1` lines should appear, and
   each module's state is `running`.
4. Each module's stderr is in `"$lab\logs\<id>.log"`.
5. To rebuild one plugin: stop the lab hub, copy the new exe over the one in its lab folder,
   start the hub again. (Hot swap of a dev build without a hub restart is H2.7.)

Then run #995's steps 2 to 5 on the module pages.

Clean up: stop the lab hub (only that process, by its pid), then delete `$lab` and the target dir.

## Lab control (#1003)

A lab hub can be driven from a script, so the tray, keyboard and flicker checks don't need hands.
`hideout.exe --lab-do <verb> [args]` sends one line to the lab hub's control pipe
(`\\.\pipe\hideout-lab-<user><folder suffix>`, current user only, no remote clients) and prints
the hub's answer, one JSON object with `"ok"` (exit 0 when ok). The client opens no window and
starts nothing. Code: `crates/hideout-shell/src/lab_control.rs`.

**Only a lab hub serves it.** Lab mode must be on (`HIDEOUT_LAB=1` or `--lab`, with a
`HIDEOUT_CONFIG_DIR` that is not the user's hub folder, as above). The user's hub (default
folder) never serves it, whatever the environment says: it starts no thread, no pipe and no
plugin. A lab hub has one thread blocked in `ConnectNamedPipe` and an egui plugin that counts
passes. The accessible tree is built only after the first request. `hideout.log` says
`lab control: on, \\.\pipe\hideout-lab-…`, then one `lab control: <verb>` line per request.

| Verb | What it does |
|---|---|
| `state` | JSON: `tabs` and `active_page`; per window (`main`, `flyout`, other viewports as `popouts`) the accessible nodes as last drawn (role, name or text, selected, disabled, focused), `focus`, `on_screen` / `open` / `visible`, `passes`, and the flyout's `geometry` (window, monitor, work area); `foreground` (main, flyout, menu, tray, other); `tray.events` and `tray.last` (tray events that reached the hub's handler) and `tray.menu` (the open tray menu's items: text, enabled, checked, highlighted); `loop.wakes` (event-loop wakes since start) and `loop.root_passes`. |
| `frames <ms> [<from_t>]` | The frame log from `from_t` (default: now) for `ms` (at most 10 s): one row per pass of each window, with whether the main window was on screen and the flyout window visible; passes per window; the first and last time the flyout was visible. |
| `tray-click` | Posts `WM_LBUTTONDOWN`, `WM_LBUTTONUP` as tray-icon's callback message to its window. |
| `tray-double-click [<gap_ms>]` | Down, up, a gap (default 150 ms), `WM_LBUTTONDBLCLK`, up: Windows' order for a double click. |
| `tray-menu` | `WM_RBUTTONDOWN`, `WM_RBUTTONUP`: tray-icon opens the tray menu. Default desktop only: on a quiet-launch hidden desktop tray-icon drops the message (`GetCursorPos` is denied), see `lab-quiet-launch.md`. The same holds for every tray verb. |
| `tray-key-select` | What the shell sends for Enter or Space on the icon (Win+B, arrows). With notify version 0, which tray-icon 0.24 uses, that is the right-button pair, so it opens the menu. |
| `menu-key <down\|up\|left\|right\|enter\|esc\|home\|end>` | Posts the key to the open tray menu's window (`#32768`), for the menu's own keyboard loop. |
| `menu-pick <text>` | Closes the open tray menu and posts the item's `WM_COMMAND` to the tray window, which muda turns into the menu event. With no menu open (a hidden desktop opens none) it picks from the tray model instead and runs the item's command through the app's own handler. |
| `tray-menu-model` | The tray as the app holds it, no open menu or cursor needed: `glyph` (the state), `line` (the menu's status line), `tooltip` and `items` (id, text, enabled, checked). `state.tray` carries the same four fields. |
| `set-theme <light\|dark\|system>` | Sets the main window's theme in the hub's next frame, as the Settings page would, without touching the saved preference. For light and dark captures. |
| `set-size <w> <h>` | Resizes the main window's inner size (points, 300 to 4000 each) in the next frame; `set-size 480 800` is the narrow capture. |
| `key <chord> [main\|flyout]` | A chord (`ctrl+k`, `shift+tab`, `esc`, `enter`, `down`, `f6`) as key press and release in the window's next egui pass. Without a window named: the foreground one, else an open flyout, else the main window. |
| `text <text>` | A text event, for typing into the focused field. |
| `click <name>[#n] \| @<i> [main\|flyout]` | AccessKit Focus and Click on the node with that accessible name (or text), on the `n`-th node with it, or on node `i` of `state`. This is what a screen reader or UI Automation sends. |
| `focus <tab or page>` | The same on a tab (or sidebar entry) of the main window: makes it the active page. |
| `open-flyout` / `close-flyout` | A tray click if the flyout is closed / Esc into the flyout if it is open. |
| `close-window` | Posts `WM_CLOSE` to the main window, which closes it to the tray. |
| `set-setting <module> <name> <value>` | Changes a module setting in the main window's next frame through the Settings form's own path (`settings.set` to the module), for a field a script can't type into (a file picker). The value is JSON when it parses (`10`, `true`), else text (a path). |
| `add-folder <path>` | (#1940) Adds a project folder without the Windows folder picker, which UI Automation can't fill. `<path>` is a full path to a real folder (quotes are fine). In the main window's next frame the hub gives the page on screen's **Choose folder** button that path as the picker's answer, through the same code (`PanelHost::pick_done`), so the page sends its module the same `picked` event and the rows after it are the real ones. Open the page with the button first (the Workbench's New conversation page). Refused with what to do next for a missing path, a relative path, a file, or a link or junction, and when the page on screen has no such button. The installed build refuses it (it serves no lab control): "add-folder is for developer builds only; in this build use Choose folder on the Workbench page instead". On-call's invocation: `hideout.exe --lab-do add-folder C:\path\to\folder`, with the lab hub's `HIDEOUT_CONFIG_DIR` set as for the other verbs. |
| `update-ready <module> [<reason>]` | (#1096) **Update ready**: stages an update of the running lab module through the supervisor's update step; its `module.drain` answer reads as busy with `<reason>` (default "a lab check"). Answers `{"module", "state": "update-busy"}` once the state is reached. |
| `update-waiting <module> <permission>...` | (#1096) **Update waiting for you**: an update that adds those permissions (`devices.read`), so it waits for Review. No drain. |
| `updating <module>` | (#1096) **Updating…**: the drain answer reads as done; the old instance gets `module.exit` (5 s, then its job ends, not a crash) and the new one starts. |
| `quarantine <module>` | (#1096) Quarantines the module's panels in the main window's next frame (the panel host's own quarantine), which hands it to the supervisor as a broken panel does: `quarantined`, the card, the module stopped. Answers the supervisor's state after it. |

The four state verbs are lab only twice over: lab control is served by a lab hub only, and the
supervisor refuses them unless lab mode is on for the folder and the module is a lab module
(`<config>\lab-modules\<id>\`). The user's hub never sets them. The update verbs answer once the
state is reached (each policy step wakes the wait); a module that never answers its drain is
answered for by the router's 30 s call timeout, so a verb can take that long, and gives up at 35 s.

An action answers after the pass that took it and the frame after that (at most 2 s + 0.5 s; an
action no pass took is dropped). A window that isn't on screen is refused at once.

**Same code path.** The tray verbs post the messages Windows sends a notification-area icon to
tray-icon's own window. tray-icon's window procedure makes its `TrayIconEvent` (or opens the
menu), and the hub's handler runs as for a real click. Keys and clicks enter at egui's input,
before the hub's frame reads it.

**What it does not prove** (each stays one hand check, listed below):
- that Windows delivers a real click, double click or key to the icon: the shell's own messages,
  its double-click timing and the keyboard focus in the notification area;
- that the keyboard reaches the hub window through Windows and winit (keys enter at egui);
- foreground rights: `SetForegroundWindow` after a posted message can be refused where a real
  click is allowed, so closing on focus loss isn't tested;
- how anything looks: the `--capture` PNGs are for a person or the designer to look at;
- toasts, the browser that Update Hideout opens, taskbar edges and a second monitor.

### `scripts/lab/hideout_lab_checks.py`

Runs the steps below against a lab hub and prints PASS, FAIL or BLOCKED per step, with
`--capture` PNGs in `<lab>\lab-shots`. It needs `FOXGLOVE_APP_OK=1` and refuses the user's hub
folder. With `--start` the hub runs on its own hidden desktop through `quiet-launch.ps1` (G5), so
nothing shows on the user's desktop; a step that needs a real cursor or an open menu can't run
there and reports FAIL or BLOCKED, never a window.

```powershell
$env:FOXGLOVE_APP_OK = '1'
python scripts\lab\hideout_lab_checks.py --app "$bin\hideout.exe" --lab $lab --start
# Against a lab hub that already runs (HIDEOUT_LAB=1, HIDEOUT_LAB_CAPTURE=1): leave out --start.
# One group only: --only flyout, --only pages, --only supervisor or --only states.
```

Scripts that start a hub through `QuietHub.start()` must not ask the lab pipe anything (`--lab-do`,
`state`) until `start()` returns. Each such call is a short-lived process with the hub's own file
name, and `quiet-launch.ps1` refuses to launch while one is alive ("already running").
`start()` itself waits for the launcher's `QUIET-LAUNCH` line before its first poll.

### Pages at 150 % without a display change

A lab hub started with `HIDEOUT_LAB_SCALE=1.25` or `1.5` draws its window at that many pixels per point;
no display setting changes, and `hideout.log` says `lab: drawing at 150 %`. Only a `lab-switches` build
serving lab control reads it.

```powershell
$env:FOXGLOVE_APP_OK = '1'; $env:HIDEOUT_LAB_SCALE = '1.5'
python scripts\lab\hideout_lab_checks.py --app "$bin\hideout.exe" --lab $lab --start --only pages --shots "$lab\shots-150"
Remove-Item Env:HIDEOUT_LAB_SCALE
```

Delete `$lab\logs\hideout.log` first, so an older run's line cannot count. The line is written only
when the scale changes: on a display already at that scale there is none.

PASS: the run's `RESULT PASS`, the log line, and PNGs whose pages are not clipped or overlapping (a
person or the designer looks).

### What the search bar announces (`hideout_search_events.py`, #1050)

With the lab folder built by "On-call steps" (three or more lab modules) and its hub stopped:

```powershell
$env:FOXGLOVE_APP_OK = '1'
python scripts\lab\hideout_search_events.py --app "$bin\hideout.exe" --lab $lab
```

It seeds two unclean closes so the start enters safe mode, presses Find the app that breaks Hideout and,
5 s later, It's fine, through UI Automation on a hidden desktop, listens for 120 s, then stops the search
and puts `hideout.toml`, `run\hub-run.json` and `run\bisect.json` back.

PASS: both presses go through; round 1 is announced once; "Round 1 was fine. Round 2 ... started." is
announced once; no event holds the minute line; no round text comes twice; the bar is a `Group` named
Finding the app that breaks Hideout. No named event at all is BLOCKED. The minute line counts only if it
was seen to change: the second press came at least 61 s before the listening ended and the tree read
afterwards says "ends in 1 min" to "ends in 4 min", else BLOCKED. Also BLOCKED, with nothing started: an
exe that is not a `lab-switches` build, or another `hideout.exe` already running (leave the user's own
running and run this later). By hand: Narrator saying it, and
the minutes left holding while the PC sleeps. The counting itself: `docs/scripts/uia_start.md`.

**Automated now** (step numbers from the PRs' lab steps):
- #997 1: a tray click opens the flyout with the default tiles (Focus timer, Mic mute), against
  the taskbar and inside the work area, with a capture.
- #997 1: a double click opens the main window, and the frame log says whether the flyout was on
  screen first. A FAIL gives how long it was on screen: that is the flicker to file.
- #997 2: a second click closes the flyout and it stays closed; Esc closes it.
- #997 4: ··· > Hide tile, then Edit tiles shows the tile unticked; tick it, Done;
  `hideout.toml` has `[tray]`.
- #997 5: Open Hideout opens the main window and closes the flyout; a tile's "Open <Module>"
  opens its page; keyboard select on the icon opens the tray menu, and arrows and Enter pick
  Open Hideout.
- #991 keyboard: the flyout opens with the first tile focused; Right and Left move between
  tiles; Space presses the Focus timer's Pause (and again for Resume); Shift+F10 opens the
  tile's ··· menu with "Open <Module>" focused; Esc closes the menu, not the flyout, and the
  focus is back on the tile (capture `991-flyout-keyboard`); Enter opens the tile's page.
- #997 8: OBS Change, type, Cancel: back to "Saved" (BLOCKED unless a password is saved).
- #1019 (hard gate, runs first): main window hidden, a tray click shows and draws the flyout
  within 1 s, and after it closes the hidden hub wakes 2 times a second or fewer.
- #997 9: the hidden hub's loop wakes stay at 2 a second or fewer, before and after the flyout.
- #995 1: the sidebar lists every lab module, and `hideout.log` has the manifest line.
- #995 2: Focus timer page: Keys lists its two actions, and Pause is clicked.
- #995 3: Corsair iCUE: Settings shows the SDK file field, a path set through it (`set-setting`,
  the form's path) lands, and `settings.json` appears.
- #995 4: OBS How to opens How to connect (BLOCKED when the page has no How to; it has one only while
  OBS is open and its WebSocket server does not answer).
- #995 5 and #1004: one kill shows the crash bar (two lines, Open log, no Restart now) and
  leaves the tray menu's status line alone, then the page comes back live. Five kills show the
  stopped card with Start again focused and Copy diagnostics, and the tray menu names the module.
  Esc changes nothing; Enter starts it again.
- #1093 2 (`--only states`, #1096): a lab module whose `module.toml` asks for a newer hub is
  listed (`hideout.log`: `lab: <id>: listed from …, needs hub 1.9 …; not started`), never runs,
  its Apps page row reads Needs a newer Hideout with Update Hideout, and the tray menu names it.
  BLOCKED unless one lab module's `module.toml` says `hub = "1.9"` before the hub starts.
- #1093 3: on the Focus timer, `update-ready` shows Update ready / "Waits until you finish a lab
  check" / Force / Not now; Not now clears it; Update ready again and Force swaps (Updating…,
  then live); `update-waiting … devices.read` shows Update waiting for you with the permission,
  Review greyed and Not now; `updating` shows "Updating… Your place on this page is kept." and
  then the page is live again.
- #1093 4: `quarantine` on OBS (else iCUE or Mic mute) shows "<Module>'s page couldn't be shown"
  / "Hideout stopped twice while drawing it." with Start again focused, the tray stays quiet,
  and Enter (Start again) runs it again with its page released.

**Still needs a human** (one check each; these stay in #90):
1. A real click on the tray icon opens the flyout, and a real double click opens the window
   (Windows delivers them). Note any flash.
2. With the flyout open, click on the desktop: it closes (focus loss).
3. Win+B, arrow to the Hideout icon, Enter, then Shift+F10 or the Menu key: the tray menu opens.
4. The taskbar on the top, left and right, or a second monitor at another scale: the flyout
   follows.
5. The flyout has no taskbar button.
6. Update Hideout opens the releases page in the browser (a lab module with `hub = "1.9"` gives
   the row, #1096). On a catalog module's card and Apps page row it opens the release its catalog
   names instead, when its entry has `min_hub_release` on the releases page (#991); a lab
   module and the tray's stay on the releases page.
7. The stopped toast shows, and its Start again and Open <Module> work.
8. #996's visual steps: the room map moves smoothly, pauses when minimised or on another tab,
   and follows "animation effects" off.
9. A look at the `lab-shots` PNGs (the designer's taste check) when a step's drawing changed.
10. With the flyout open, the Menu key (the key with a menu on it) opens the focused tile's ···
    menu, as Shift+F10 does (the lab's `key` can't send it: egui has no Menu key).

## Where the logs live (local services, the Workbench's wake)

- The hub that owns the router writes `%LOCALAPPDATA%\Hideout\logs\hideout.log` (1 MiB, one old
  file `hideout.1.log`); a second launch only adds its "another hub runs" lines. Local-service
  lines: `local services: module:<app> asks local.service.start <id>`, `... started <program>`,
  `... <name> not started: <why>` (a command that didn't start says so, e.g. `it would stay in a
  job`; only a service that never answered says `didn't answer within <start_s> s`), and
  `router: <app> local.service.start refused: <code> <id>: <why>` for a refusal before the hub's
  service (no permission, not in the manifest).
- An app's stderr is `logs\<app id>.log`: the Workbench's is `hideout.workbench.log`, one
  bounded line (`workbench: ...`, at most 240 characters) per failed hub call (method, code, id;
  the hub's words only for `local.service.*`), per failed server word, and per change in why the
  warm-up did or didn't ask the hub to start the server. Never chat text, file contents or keys.
  A start that fails on the engine's files adds one line (up to 480 characters): `workbench: the engine didn't
  start: <cause>; looked in <folder>, <source>`, naming the folder looked in, the `engine_install` file read or the
  runtime folder, and the file or pin that failed. In a lab hub, `engine_install` goes in
  `<hub>\lab-app-data\hideout.workbench\workbench.toml`, not `<hub>\workbench`; with none, the user's installed
  engine is used read-only (#2015).
  The same failure (and an Engines Test that finds the engine missing) also goes to the **hub's** `hideout.log`
  (contract 1.52 `module.log`), as `WARN ... hideout.workbench: engine claude-agent 0.115.1 (claude-agent-acp.exe) can't
  be used: <cause>; env: PATH entries N (not used to find the engine), LOCALAPPDATA set|unset, HIDEOUT_HOME ...,
  HIDEOUT_CONFIG_DIR ..., FOXGLOVE_CONFIG_DIR ..., HIDEOUT_PIPE the user's hub|another hub's|unset; looked for it in:
  <setting>; the hub's runtime folder <folder>: <folder missing | program missing | not a file | access denied | a
  network or device folder, not looked at | the program is there>; the user's runtime folder ...`. One line, at most
  1000 characters, 20 per 10 minutes per app and 60 from all apps; no variable's value, no prompt, no key. A network
  (`\\server\share`) or device `engine_install` is never looked at. The engine is never looked for on PATH: "Claude's
  helper program" is the pinned `claude-agent-acp.exe` bundle, which the Hideout installer does not carry yet (#1770);
  a PC without it gets "Claude's helper program isn't installed on this PC, so your message wasn't sent. Every
  conversation needs it, including ones that use the model on this PC. This version of Hideout can't install it yet:
  ask whoever set up Hideout on this PC to install it, then press Retry."
  A Workbench started by a hub older than contract 1.48 (no data root handed) still finds a moved root: when
  `<hub>\app-data\hideout.workbench` (`lab-app-data` for a lab hub) holds `migrated.json` or an unfinished copy, it opens
  that root like a handed one, so conversations are not hidden, and shows the "old folder is newer" note when the old
  `<hub>\workbench` changed after the move. It never writes the old folder (#2007).
- Read these from an agent session through `\localhost\C$\Users\<user>\AppData\Local\Hideout\
  logs\`: a packaged app's own view of `%LOCALAPPDATA%` can be a virtualized copy that holds
  only what was written from inside it.

## Gaming mode rows (On-call, real window, #1987)

For the real-window pass after an app-main swap: 5+ idle minutes, never while the user games.
Setup: a lab hub (its own `HIDEOUT_CONFIG_DIR`, outside `%LOCALAPPDATA%`) whose `games.toml` in
that folder lists `%TEMP%\hideout-lab-game\Lab Game` (a lab hub reads only that file, never the
built-in list). Put a copy of a windowless program in that folder and start it with
`run-hidden.vbs`. Check each row by UI Automation (the accessible name equals the visible
text) and, where marked, one tray shot. Each row is one action and one expected line.

| # | Action | Expected |
|---|---|---|
| 1 | Open the tray menu with no game running | Item `Gaming mode`, unchecked; no `I'm not gaming` |
| 2 | Start the lab hub and open the tray menu at once | Item `Gaming mode: checking for games…`, unchecked |
| 3 | Start the program named `Lab Game`, open the tray menu (tray shot) | Item `Gaming mode: Lab Game is running`, checked; `I'm not gaming` right below it |
| 4 | Run `hideout --gaming` while it runs | `on (Lab Game is running)`, exit 3 |
| 5 | Open the Workbench Engines page | `Paused while Lab Game is running. Not playing? Choose "I'm not gaming" in the tray menu.` |
| 6 | Open the Workbench search while it runs | `Search is paused while Lab Game is running. It carries on by itself when the game closes, or choose "I'm not gaming" in the tray menu.` |
| 7 | Queue a picture in Making while it runs | `Paused while Lab Game is running: 1 waiting. Making carries on by itself when the game closes, or choose "I'm not gaming" in the tray menu.` |
| 8 | Let a Workbench turn fail while it runs | `Paused while Lab Game is running. Not playing? Choose "I'm not gaming" in the tray menu, then press Retry.` |
| 9 | With the keyboard only, open the tray menu, press Down to `I'm not gaming`, press Enter | Item `Gaming mode: off, you said you're not gaming`; `I'm not gaming` gone |
| 10 | Look at the Workbench Engines page after row 9 | The paused line is gone; nothing is held |
| 11 | Run `hideout --gaming` after row 9 | `off (you said you're not gaming; Lab Game stays set aside until it closes)`, exit 0 |
| 12 | End the `Lab Game` process | Item `Gaming mode` |
| 13 | Start `Lab Game` again | Item `Gaming mode: Lab Game is running` again, `I'm not gaming` shown |
| 14 | Choose `Gaming mode` (turn it on) while it does not run | Item `Gaming mode: turned on by you`, checked; no `I'm not gaming` |
| 15 | Open the Workbench Engines page | `Paused because you turned on Gaming mode. Turn it off in the tray menu to continue.` |
| 16 | Stop the app watch (end its worker) with Gaming mode off | Item `Gaming mode: can't check for games`; `hideout --gaming` prints `unknown (Hideout can't check for games right now. Turn on Gaming mode in the tray menu while you play.)`, exit 6 |
| 17 | Open the Workbench Engines page in row 16's state | `Hideout can't check for games right now, so nothing pauses for them. Turn on Gaming mode in the tray menu while you play.` |
| 18 | With the keyboard's game layer on and no game, open the tray menu | Item `Gaming mode`, unchecked; `hideout --gaming` prints `off (keyboard game layer is on; it pauses nothing)`, exit 0 |
| 19 | Install the Workbench update that adds the two reads | The update review lists two new read permissions (`hub.gaming.why`, `hub.gaming.games`); Allow works; the paused lines above name the game |

## Journey check (#2121)

A small, repeatable check of the moments where a user can lose work, control of an input device,
or a working installation. It reuses the lanes above (A gate, B hidden desktop, C real desktop);
it adds no tool and no tracker. Run it when a merged batch is installed, after a swap or a flash,
or after a reported symptom, never on a timer and never while the user is gaming.

**Where results go:** one comment per run on #1848. Steps only Brandon can do go to #90 as one
action each. Add a one-line note on a row's own issue only when its status changes.

```
Journey check, run <n> · build <hub short sha> / <Foxglove short sha> / firmware L <sha> R <sha or "not read">
Environment: <real install | lab hub | hidden desktop | real desktop> · PC idle <s> · game-check <0|3> · keyboard <USB|BT|none>
Trigger: <merged batch | swap | flash | symptom #...>

| Row | Step | Lane | Status | Evidence | Carried from |
```

- **Status** is PASS, FAIL, BLOCKED or UNVERIFIED. BLOCKED means a precondition outside the test is
  missing (no keyboard, a game running, firmware not built, needs Brandon) and says what it waits
  for. UNVERIFIED means the step ran but its evidence cannot decide. Neither counts as a pass.
- A BLOCKED or UNVERIFIED row is copied into every later run with the run numbers, until it gets
  PASS or FAIL or is cut on purpose.
- **Evidence** is a log line, test name, file path or screenshot path, never chat text.
- A reading that was not taken says "not read", never 0, "off" or blank.
- The run is FAIL if any row failed, BLOCKED if none failed but one is blocked, else PASS.

### J1 Sign in, reconnect the keyboard, sleep and resume (#1837, #1645, #1650)

| # | One action | Expected | Lane |
|---|---|---|---|
| 1.1 | Read the Startup folder and the HKCU Run key | Entries match the #1837 decision: one owner of sign-in | A (read) |
| 1.2 | Sign out of Windows, then sign in | One tray icon per the decision; the keyboard's screens show within 30 s | Brandon |
| 1.3 | Unplug the keyboard's USB cable | "Keyboard not connected"; battery and layer "not read", never 0 | Brandon, hardware |
| 1.4 | Plug it back in | Reconnected within 10 s; lights owner back to the one that held it | Brandon, hardware |
| 1.5 | Display off, then on (`scripts/lab/pc_away.py`) | Both halves dark, then lit | C, hardware |
| 1.6 | Sleep, then wake with a key | Keyboard lit and typing works; no key is held | Brandon, hardware |
| 1.7 | Type one letter in a text box | A lowercase letter (no stuck Shift) | Brandon |
| 1.8 | Tray > Quit, wait 30 s, read the lights owner with `foxglove-lab` | Owner is the keyboard's own | C, hardware |
| 1.9 | Start the app again | Owner is the app's within 10 s, or the keyboard's own if the app has no look set | C, hardware |

1.8 is BLOCKED (not FAIL) while Windows Dynamic Lighting holds the keyboard; say "Dynamic Lighting on".

### J2 Start a game during background work, then exit (#1994, #2093)

| # | One action | Expected | Lane |
|---|---|---|---|
| 2.1 | Gaming-hold tests (`crates/hideout-workbench/tests/gaming.rs`, `spindown.rs`) | No load while gaming; a running reply finishes; Retry loads once after | A |
| 2.2 | Keyboard GAME layer alone (`crates/hideout-router/tests/gaming.rs`) | Compute is not held | A |
| 2.3 | After the user's own game session, read the logs only | The hang watchdog is quiet; wake rate within the #2093 baseline; no model load or queue run inside the hold; nothing restarts without a Send or Retry | C (read) |
| 2.4 | During a game, Alt+Tab to Hideout | The window answers within 1 s | Brandon, only when gaming anyway |

### J3 Cancel, switch conversations, quit during startup, reopen (#2086, #2102, #2108, #2110, #2111)

| # | One action | Expected | Lane |
|---|---|---|---|
| 3.1 | Local service and spin-down tests (`crates/hideout-services/tests/local.rs`, `crates/hideout-workbench/tests/spindown.rs`) | A start under way is ended on quit; a new conversation keeps its model | A |
| 3.2 | Reopen and stop tests (`crates/hideout-acp/tests/fake_agent.rs`, `generate.rs`) | No step runs again; a stopped job leaves nothing running | A |
| 3.3 | Lab hub: Send on a new conversation, quit within 5 s | The quit ends within its limit | C |
| 3.4 | Read the process list and port 1234 | No stray model server; the record matches | C (read) |
| 3.5 | Restart the lab hub, then Send again | Conversation list intact; the draft is kept or shown as not kept; the engine starts once | C |

### J4 Upgrade and recover after an interruption (#2120, #2112, #1840)

| # | One action | Expected | Lane |
|---|---|---|---|
| 4.1 | `scripts/ops/test-deploy-hideout.ps1`: fail the swap at each step, in deploy and in rollback, and kill it midway | The next run or recovery leaves a whole set (hub, apps, manifests, record agree); an incomplete backup is never offered; a second run changes nothing | A |
| 4.2 | After each real swap, read the build marks of hub, apps and the installer record (`scripts/hideout_build_mark.py`) | All the same build; settings unchanged | C (read) |

Until 4.1 covers every case it is UNVERIFIED, not PASS.

### J5 Bluetooth host change with keys held (#2097)

| # | One action | Expected | Lane |
|---|---|---|---|
| 5.1 | Simulated host-change test (`tests/zmk-sim`) | Released reports reach the host being left, and the new host starts clean | A |
| 5.2 | Hold a mouse-button key on PC A, switch to profile 2, move the mouse on PC A | Nothing is held on PC A | Brandon, hardware |
| 5.3 | Type one letter on PC B | One letter, no stray click | Brandon, hardware |

Rows 5.2-5.3 are BLOCKED until the firmware change is flashed and a second Bluetooth host is at hand.
