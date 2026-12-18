# Windows installer (first pass)

Foxglove uses cargo-wix and WiX Toolset **3.14** (WiX 4+ is not compatible).
On Windows, install the Rust MSVC toolchain, Visual Studio C++ build tools and
WiX 3.14, put WiX's `bin` directory on `PATH`, then:

```powershell
cargo install cargo-wix --version 0.3.8 --locked
cd app
cargo build --release --locked
cargo wix --no-build --output target/wix/foxglove-x64.msi
```

The definition is `app/wix/main.wxs`; cargo-wix discovers it automatically.
This package targets x64 Windows. Its version defaults to `app/Cargo.toml`;
override it with `cargo wix --no-build --install-version 0.1.1`. Use increasing MSI
versions (major/minor <= 255, patch <= 65535). Keep the UpgradeCode fixed.
CI builds the MSI on every run (`app.yml`) and the unsigned MSI is content-verified; install/uninstall
tests on the user's profile are still running (On-call).

## Installed files and startup

The MSI installs **per user** (#444): `foxglove.exe` and `LICENSE` go to
`%LOCALAPPDATA%\Programs\Foxglove`, with a Start menu entry for the installing user. Everything
it writes is under `HKCU` (`Software\Foxglove\Installer`). It needs no UAC, so installs and
updates run without elevation. Another Windows user installs their own copy. It reuses
`app/resources/icon.ico`, which `app/build.rs` also embeds in the exe. No firmware or art is
bundled.

The app keeps that Start menu entry too (#856): at startup it makes `Foxglove.lnk` in the user's
Start menu Programs folder when it's missing, or repairs it when the file it starts is gone, so
a copy run outside the MSI can be found in Start as well. One starting another exe that exists
is left alone; dev builds and test runs never write it. `--uninstall-cleanup` removes it when it
starts this exe.

**Start with Windows** is a switch per product: Foxglove has its own (below) and Hideout has its own; Foxglove learns whether Hideout starts it. The switch is in **App -> Startup and
updates -> Start with Windows** and is on by default.
- It is a shortcut, `Foxglove.lnk`, in the user's Startup folder. Its command line is
  `foxglove.exe --tray`. Windows' on/off state for it is the `Foxglove.lnk` value under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder`,
  so Windows' Settings › Apps › Startup lists it with its own toggle and the switch follows it.
  Until 0.2 the entry was the `HKCU\...\Run` value `Foxglove`; at startup the app moves such a
  value (one starting this exe) to the shortcut, with its on/off state.
- Turning the switch on or off writes what Windows' own toggle writes (StartupApproved enabled or
  disabled). Turning it on also makes the shortcut when it is missing or starts another exe.
- Startup never turns it back on: disabled in Windows, the switch shows off, and a shortcut that
  was removed stays removed. With the switch on, the app makes the shortcut only when it never
  made one, and repairs it when the file it starts is gone. One starting another exe that exists
  (a second install) is left alone. Dev builds and test runs never write it.
- The MSI writes no startup entry. On uninstall (not on an upgrade), it runs
  `foxglove.exe --uninstall-cleanup` as the user, which removes the shortcut and its
  StartupApproved value, and any old Run value, each only if it starts that exe.

A start without arguments (by hand, the Start menu entry) opens the Settings window.
`foxglove.exe --tray` starts in the tray instead: Settings stays closed until the tray opens it,
and when Foxglove is already running that one is left as it is. The Startup-folder entry carries
it, so sign-in is quiet; a Startup shortcut made before, starting this exe without it, is
rewritten in place with it at startup (Windows' on/off toggle for it stays). On-call's restarts
use it, and so do the app's own relaunches (after a GPU reset, after registering the identity
package).

Uninstall removes the installed files, the Startup and Start menu shortcuts, the installer's
registry values and the app's old Run value (if still there). It never removes user settings or
cached keymaps. Major upgrades replace the previous package and reject downgrades. Quit the running app before upgrading or uninstalling;
the in-app updater does this for you.

### Moving from 0.1 (per machine) to the per-user MSI

0.1.0 was a per-machine MSI in `%ProgramFiles%\Foxglove`. Windows Installer can't upgrade a
product from one install scope to the other: a per-user MSI doesn't see the per-machine one, so
it would install next to it (two apps, two Start menu entries, both competing for the keyboard).
So the per-user MSI checks for `%ProgramFiles%\Foxglove\foxglove.exe`. When it finds it, it stops
before changing anything, with this message:

> Foxglove 0.1 is installed for all users. Uninstall it first in Settings > Apps > Installed apps
> (your settings and keymaps are kept), then run this installer again.

The clean migration:
1. Quit Foxglove from the tray.
2. Uninstall **Foxglove** in Settings › Apps › Installed apps. This takes one UAC prompt, as it
   is the old per-machine package. Settings and keymaps in `%APPDATA%\Foxglove\config` stay.
   If 0.1's "Start with Windows" option was on, its Run value goes with it.
3. Run the new MSI. No UAC. Start Foxglove; with the switch on (the default, or as you left it),
   it makes the Startup shortcut for its new path.

If the message still appears right after uninstalling 0.1, the old exe was still running and
Windows removes it at the next restart: restart, then run the MSI again.

0.1 never installs an update by itself: its build has the placeholder update key, so it only
says automatic updates are off and links to the releases page. So users meet this message only
when they run the new MSI themselves. Nothing is half-installed. After step 2 every update is
per user and silent.

## Two products: Hideout and Foxglove (planned, not yet shipped)

Status: **planned.** A Hideout installer can be built locally (H5.6, below) but is unsigned,
unpublished and not yet lab-verified; no `hideout-v*` tag or release exists. Everything marked "planned" here describes the
target, not what a download does today. Foxglove's installer, described above, is unchanged.

Hideout is its own app: the host that runs Foxglove, Vulpes and other modules. **Foxglove is not
renamed.** It keeps its name, exe, MSI, UpgradeCode, tags, shortcuts, config and data where they
are, and no data is moved or copied when Hideout is installed.

| | Foxglove (shipped, unchanged) | Hideout (planned) |
|---|---|---|
| Install folder | `%LOCALAPPDATA%\Programs\Foxglove` | `%LOCALAPPDATA%\Programs\Hideout` |
| Installer | `foxglove-x64.msi`, UpgradeCode `40F2C6EE-F034-4FE5-91BC-65F1E74F7D24` | `hideout-x64.msi`, a **new** UpgradeCode (a test pins it different from Foxglove's) |
| Install record | `HKCU\Software\Foxglove\Installer` | `HKCU\Software\Hideout\Installer` |
| Release tags | `app-vMAJOR.MINOR.PATCH` (`.github/workflows/app.yml`) | `hideout-vMAJOR.MINOR.PATCH`, its own workflow |
| Updater reads | `app-v*` only | `hideout-v*` only; refuses a manifest whose `product` is not `hideout` |
| Sign-in shortcut | `Foxglove.lnk` (`--tray`) | `Hideout.lnk` (`--tray`), only if the user turns it on (needs its own go) |
| Data | `%APPDATA%\Foxglove\`, `%LOCALAPPDATA%\Foxglove\updates\` | `%LOCALAPPDATA%\Hideout\`, `%APPDATA%\Hideout\modules\<id>\settings\` ([contract](hideout-contract.md) 2.3) |

- The two install in separate folders, in either order, or one without the other. Neither installer
  touches the other's files, shortcut, registry key or data. Uninstalling one leaves the other
  working; Hideout's home folder stays after uninstall, as Foxglove's does.
- Because the UpgradeCodes differ, Windows Installer never treats one as an upgrade of the other.
  A Foxglove release can never install over Hideout, nor the reverse, because each updater reads
  only its own tag prefix.
- Hideout finds an installed Foxglove through Windows Installer's own records (planned, H5.4) and
  offers **Use in Hideout**. Until the user turns that on, Foxglove runs on its own and owns the
  keyboard as it does today.
- A Foxglove run from a folder (the app-main build, no MSI) registers itself at start: it writes
  `module.toml` beside `foxglove.exe` and sets `HKCU\Software\Hideout\Modules\foxglove` to that
  folder, the key Hideout's Found card reads first (`app/src/foxglove/hideout_register.rs`). It
  skips an MSI install, a debug or worktree build, a kept `foxglove-<hash>.exe`, a test or lab run,
  and leaves another Foxglove's registration alone while that one still exists. It adds nothing to
  Hideout; the user chooses Add.
- The Hideout MSI writes no Startup entry: **Start with Windows** stays a switch in
  the app, and Hideout never reads or writes `Foxglove.lnk`.
- Rolling back is uninstalling Hideout. Foxglove was never moved, so it keeps running as before.

### Building the Hideout installer (H5.6, local and unsigned)

The Hideout installer is built, never published: no signing, no tag, no release, and nothing in
this repo runs it. It is a WiX 3.14 MSI (the same toolchain as Foxglove's) from
`crates/hideout/wix/hideout.wxs`, built with `candle` and `light` directly. The script builds
`hideout.exe` with `cargo build --release --locked -p hideout --no-default-features`, without the
`lab-switches` feature: the installed hub ignores `HIDEOUT_LAB`, `--lab`, `HIDEOUT_CONFIG_DIR`,
`HIDEOUT_HOME`, `HIDEOUT_DEV_MODE` and `HIDEOUT_DEV_UNSIGNED` (it logs one line when one is set). The exe
carries a line saying which build it is (`hideout-build: lab-switches=off`, also its first log line);
the script checks it with `scripts/hideout_build_mark.py` and packs nothing else.

```powershell
# Lists what the MSI would write (runs python scripts/hideout_installer_plan.py). Builds and installs nothing; needs no WiX or cargo.
powershell -File scripts/build-hideout-installer.ps1 -DryRun
# Builds target\hideout-installer\hideout-x64.msi (CARGO_TARGET_DIR is honoured). Needs WiX 3.14 on PATH.
powershell -File scripts/build-hideout-installer.ps1 [-Version 0.1.0] [-OutDir <folder>]
```

What it contains (Hideout only, MIT; no Foxglove file, firmware or art):
- `hideout.exe` and `LICENSE-hideout` in `%LOCALAPPDATA%\Programs\Hideout`, per user, no UAC.
- `HKCU\Software\Hideout\Installer`: `App` (install folder, trailing backslash; H5.2's Start with
  Windows requires the hub exe in it), `Exe`, `Version`, `Shortcut`.
- A Start menu shortcut "Hideout", and an uninstall (Apps) entry from Windows Installer.
- A new UpgradeCode (`0A0A820B-B3AE-427A-91A7-E7FF56509254`, pinned by a test, different from
  Foxglove's), a downgrade refusal, and a launch condition against a UNC profile.
- **Two pages (FR6).** A one-page "Install Hideout" (what it is, per user, "Free under the MIT
  license", a "Read the license" button that opens the license on its own page, and an unticked
  "I accept the terms of the license" box that must be ticked before Install is enabled; the
  user chose to keep it) and a finish page "Hideout is installed" with "Open Hideout now" ticked and the
  line that apps already on the PC stay as they are. The ticked box starts `hideout.exe` as the
  user with no arguments (WixShellExec, needs `-ext WixUtilExtension`); never `--tray`.
  Opening the MSI again shows the finish page without the box, and there is no Repair or Remove
  there (remove it in Settings > Apps).
- **No Startup entry.** The installer never creates `Hideout.lnk` in Startup; Start with Windows
  stays off until the user turns it on in the app (H5.2).
- Uninstall (not an upgrade) runs `hideout.exe --autostart-remove` as the user, which removes a
  `Hideout.lnk` the user turned on only if it starts this exe, then Windows Installer removes the
  files, the shortcut, the registry values and the (empty) folders it made. `%LOCALAPPDATA%\Hideout`
  and `%APPDATA%\Hideout` are kept; Foxglove is never touched.

Checks without WiX or running anything: `python -m unittest discover -s scripts -p "test_wix_hideout.py"`
(structure of the `.wxs`, the dry-run listing, the script never installing).

**On-call lab-verify checklist.** The user's or the Hub's go is needed before any run on the
user's PC; use the Windows test account, never the user's desktop. The artifact is untested
until then.
1. Clean test account, no `HKCU\Software\Hideout`. Record `HKCU\Software`, the Start menu and Startup
   folders, and `%LOCALAPPDATA%\Programs` before.
2. Install `hideout-x64.msi` (default, then `msiexec /i ... /qn` on a second clean account): no UAC (the MSI is unsigned, so an "Unknown publisher" / SmartScreen prompt is expected; note
   it); files, shortcut and the Apps entry (Settings > Apps > Installed apps) exist; Startup folder unchanged (no `Hideout.lnk`).
3. Record check: `HKCU\Software\Hideout\Installer` `App` is the install folder, and
   `hideout.exe --autostart-status` prints `missing` (the row can show Turn on...).
4. Reinstall the same version (upgrade in place) and an older one (refused).
5. Turn Start with Windows on, then uninstall (no window opens during it): `Hideout.lnk`, its approval value, the files, the
   Start shortcut and the whole `Software\Hideout` key are gone; the before/after snapshots match
   except the kept home/settings folders.
6. With Foxglove 0.3 installed, repeat 2 and 5: Foxglove's folder, `Foxglove.lnk` and data are
   byte-identical, and `%LOCALAPPDATA%\Programs` still exists after uninstalling Hideout (Foxglove's
   folder is in it).
7. Rollback is uninstalling Hideout; if the install is wedged, delete `Software\Hideout` and the
   folder by hand on the test account.

Not in this build (follow-ups for the UX review and H5.7): the finish page text "Hideout is
installed. Foxglove stays as it is." with **Open Hideout now**, the folder-DACL health row, the
packaged-context refusal, an installer icon, `--uninstall-cleanup` (the MSI calls
`--autostart-remove`, which does the same job today), and the release workflow.

### Putting Hideout on this PC with a script (no MSI)

`scripts/ops/deploy-hideout.ps1` is the allowed install path while the MSI stays unsigned and
unverified. It is an On-call step on the user's PC, after the user's go, never while a game runs.
It is per user only: no HKLM, no service, no system setting, no UAC, and it starts nothing.

```powershell
# build (build slot, no console window) and show the plan; changes nothing
powershell -File scripts\ops\deploy-hideout.ps1 -Build -WhatIf
# deploy a built exe (the build without lab switches; the script refuses any other)
powershell -File scripts\ops\deploy-hideout.ps1 -Exe <target>\release\hideout.exe
# back to the newest kept previous version / take Hideout off (previous versions and user data stay)
powershell -File scripts\ops\rollback-hideout.ps1 [-WhatIf]
powershell -File scripts\ops\rollback-hideout.ps1 -Remove [-WhatIf]
```

What it writes, the same as the MSI: `hideout.exe` and `LICENSE-hideout` in
`%LOCALAPPDATA%\Programs\Hideout`; `HKCU\Software\Hideout\Installer` values `App` (folder, trailing
backslash), `Exe`, `Version` (from `crates/hideout/Cargo.toml`, or `-Version`) and `Shortcut` = 1 (written last,
so nothing trusts an exe that is not there yet); the Start menu shortcut "Hideout". Hand-over and Start with
Windows trust only that recorded exe. It writes no Startup entry or Run value: Start with Windows stays off until
the user turns it on in the app.

- **Apps beside Hideout (A3 S6).** The apps listed in `scripts/ops/shipped-apps.json` (today the Workbench,
  `hideout.workbench`) ship in `Programs\Hideout\apps\<folder>\`, where the hub's Found card offers them (contract,
  "Apps next to Hideout"). `-Build` builds each in its own workspace through the build slot; `-AppExe workbench=<exe>`
  gives a built one. Each folder gets exactly two files: the program, refused unless its bytes carry the app's mark
  (`hideout-app: hideout.workbench`, so a test program such as the fake ACP agent is never shipped), and the repo's
  `module.toml`. A changed app's old files go to the same `previous\<stamp>-<version>\apps\<folder>\` (with a copy of
  `hideout.exe` when only the app changed), rollback puts back the chosen version's apps with its exe, and `-Remove`
  deletes only the two named files. Nothing is registered or started: the user adds the app from the Found card. The
  Workbench finds the pinned engine through `engine_install` in its `workbench.toml`, else in the hub's runtime folder
  `modules\hideout.claude-agent\0.115.1`. The `workbench.toml` read is the one in the data folder the app opened (a lab
  hub's is `lab-app-data\hideout.workbench`, not the old `workbench` folder); a hub other than the user's with no engine of
  its own falls back to the user's installed one under `%LOCALAPPDATA%\Hideout\modules`, read-only, pins still verified
  (looking never locks the user's folder, but a lab start that uses it holds the engine files against writes and renames
  while the lab engine runs) (#2015). The MSI (`hideout.wxs`) does not carry apps yet.
- **Idempotent.** The same exe again changes nothing; a missing shortcut or record is repaired.
- **Keeps the previous version.** A different exe already in place is moved (a running exe can be renamed) to
  `Programs\Hideout\previous\<stamp>-<version>\` with its old record (`record.json`). Nothing in `previous` is ever deleted.
  This is also Hideout's update path: run it once per merged batch after a build.
- **The update rule.** Hideout has no updater and no `hideout-v*` release exists, so it is updated by this script
  (`scripts/ops/deploy-hideout.ps1`) once per merged batch, the previous exe kept. Until a `hideout-v*` release
  exists, **Update Hideout** and "Needs a newer Hideout" open no web page: they say "Built on this PC. A newer
  app comes with the next build." Only a catalog's `min_hub_release` naming a `hideout-v*` release page brings the
  releases link back. No network check is made to find out.
- **Rollback** copies the newest kept exe back and sets the record's `Version`; the exe it replaced is kept as
  `...-rolled-back` (`-To <folder>` picks one). **-Remove** deletes the exe, license, shortcut and the record values
  (only if the record names this folder's exe; a Startup `Hideout.lnk` for this exe is first removed with
  `hideout.exe --autostart-remove`, hidden, 20 s). It keeps `previous`, `%LOCALAPPDATA%\Hideout`, `%APPDATA%\Hideout` and Foxglove.
- **Tests and the lab** pass `-Root <temp folder>`, `-RegistryRoot HKCU:\Software\<scratch>` and `-StartMenuDir <temp>`
  (`-StartupDir` for rollback). `scripts/ops/test-deploy-hideout.ps1` (in the gate) does, with fake exes, and proves the real
  `Software\Hideout\Installer` is unchanged.

### Hideout's Start with Windows (H5.2, built and tested only)

The switch is in **Settings -> Start with Windows** of the Hideout hub. It is **off by default**
and nothing turns it on: not an install, not the first run, not a startup pass (the startup pass,
`autostart::ensure`, has no caller; a test guards that).
- Turning it on is the user's click on **Turn on** in the dialog that **Turn on...** opens. Cancel
  and closing change nothing. Turning it on writes `Hideout.lnk` (`hideout.exe --tray`) in the
  user's Startup folder and the enabled `Hideout.lnk` value under `StartupApproved\StartupFolder`.
- **Turn off** writes Windows' disabled state and keeps the shortcut. **Remove shortcut** is the
  rollback: it deletes `Hideout.lnk` and its approval value, only when the shortcut starts this
  exe. Without a window: `hideout.exe --autostart-remove` (and `--autostart-status`, read-only:
  missing, on, off, foreign).
- It writes only from an installed hub: this exe must sit in the folder that
  `HKCU\Software\Hideout\Installer` value `App` names (a UNC folder never counts). The
  locally built Hideout MSI (H5.6) writes that value; without it the row says "Available once Hideout
  is installed" and writes nothing. A run on `HIDEOUT_CONFIG_DIR` / `HIDEOUT_HOME` writes nothing.
- Foxglove's `Foxglove.lnk` and its own autostart are never read or written.
- Fault avoided from the old autostart code: Windows' disabled state is never turned back on by
  the app (#684), and there is no default-on switch.

**On-call must lab-verify before this is enabled on the user's PC** (Windows test account, not the
user's desktop; the exe from an installed or lab-registered folder):
1. Fresh account, no record: the row says it is unavailable; Startup folder and registry unchanged.
2. Record `HKCU\Software\Hideout\Installer` `App` pointing at the exe's folder. Row shows **Turn
   on...**; the dialog opens; **Cancel** writes nothing; **Turn on** makes `Hideout.lnk` with the
   `--tray` argument and an enabled approval value; Settings -> Apps -> Startup lists it on.
3. Sign out and in: Hideout starts in the tray, once. Foxglove's own sign-in behaviour unchanged.
4. Turn it off in Windows' list, restart Hideout: it stays off (#684). Turn on again from the row.
5. **Turn off** then sign in: no start. **Remove shortcut** and `--autostart-remove`: file and value
   gone, `Foxglove.lnk` byte-identical before and after every step.
6. A second shortcut that starts another exe: row says another copy; the dialog warns it replaces
   it; `--autostart-remove` leaves it alone.
7. A `HIDEOUT_CONFIG_DIR` run: nothing is written at any step.
The user's go is still needed before the first enable on the user's PC.

## Current settings paths

Installation does not change these. With `FOXGLOVE_CONFIG_DIR` set, all of them go to that
folder instead (tests and lab runs).

| Data | Windows path |
| --- | --- |
| Foxglove's settings and profiles (`foxglove::store`) | `%APPDATA%\Foxglove\foxglove.toml` |
| Overlay settings (KeyPeek's, upstream format) | `%APPDATA%\Foxglove\config\settings.ini` |
| Saved Studio keymap cache | `%APPDATA%\Foxglove\config\keymap-VID-PID.studio` (four-digit uppercase hex IDs) |
| Art library | `%APPDATA%\Foxglove\config\art\` |
| Installed plugins | `%APPDATA%\Foxglove\plugins\` |
| Log | `%APPDATA%\Foxglove\logs\` |

The older per-feature files in `config\` (`connection.ini`, `screens.ini`, `layers.ini`,
`lighting.ini`, `updates.ini`, `art.json`, `art-cycle.json`) are imported into `foxglove.toml`
the first time each feature loads, then renamed `*.migrated` and kept. `screens` can also
import hostpanel's `%APPDATA%\hostpanel\config.toml`. KeyPeek's `settings.ini` stays where it
is ([profiles.md](profiles.md), Decision 1); loading it falls back to KeyPeek's
`%APPDATA%\srwi\KeyPeek\config\settings.ini`.

## Releases and validation

`.github/workflows/app.yml` runs only by manual dispatch or an `app-v*` tag. It is Foxglove's
pipeline; Hideout's releases will use `hideout-v*` tags in their own workflow (planned, see
[Two products](#two-products-hideout-and-foxglove-planned-not-yet-shipped)).
Tags must use `app-vMAJOR.MINOR.PATCH`; CI uses that version for the MSI. Both
Windows and Linux checks must pass before the release job creates/reuses the
GitHub release and uploads the MSI and exe. Manual runs retain both as workflow
artifacts without publishing a release. Firmware workflows are unchanged.

Before release, run `powershell -ExecutionPolicy Bypass -File scripts/check.ps1`.
On a Windows test account, also verify:
- a default install with no UAC prompt, the Start menu entry, and startup at sign-in (the app's
  switch);
- a silent install (`msiexec /i foxglove-x64.msi /qn`, no elevation);
- upgrade and downgrade handling;
- the 0.1 per-machine guard message;
- uninstall with settings and cache files present: the Startup shortcut (and any old Run entry) and the Start menu shortcut go,
  and those files stay.

## Auto-update

The app checks once shortly after startup (unless disabled) and on **Check now**
in Settings. It selects the highest stable `app-v` SemVer release, ignoring
firmware tags, drafts, prereleases and versions at or below the installed version.
There is no periodic update check. Windows offers installation; other platforms
link to the release. A placeholder public key disables network checks.

Generate an Ed25519 key pair in a trusted environment:

```powershell
cargo run -p foxglove-update --bin foxglove-update-sign -- keygen
```

Store the printed private seed as the repository Actions secret
`FOXGLOVE_UPDATE_KEY`. Put only the printed base64 public key in
`app/resources/update-key.pub` before building the app, and copy that file to
`crates/hideout-supervisor/resources/update-key.pub` for the hub (a test fails
while they differ). Never commit the private key. Existing installations trust their embedded key; changing it requires a
release signed by the previous key and a coordinated key transition.

The release job requires the secret and produces `foxglove.exe`,
`foxglove-x64.msi`, `latest.json`, and `latest.json.sig`. The latter is a base64
Ed25519 signature over the exact JSON bytes (including whitespace). The manifest
contains (shown compact; the file written by `foxglove-update-sign` is pretty-printed):

```json
{"version":"1.2.3","tag":"app-v1.2.3","msi":{"name":"foxglove-x64.msi","url":"https://github.com/BanditF/foxglove/releases/download/app-v1.2.3/foxglove-x64.msi","sha256":"64 hexadecimal characters","size":12345},"notes":"Release notes","published":"2026-10-23T00:00:00Z","exe_sha256":"64 hexadecimal characters"}
```

`exe_sha256` (#1185) is the SHA-256 of the released `foxglove.exe`, the same file
attached to the release. The release job computes it from the downloaded
artifact (`sha256sum release/foxglove.exe`) and passes it as
`manifest --exe-sha256 <hex>`; it fails the release if the exe is missing, the
hash is not 64 hex characters, or `latest.json` lacks the field, so a release
never ships without it. The field is part of the signed bytes, so the app's
signature check covers it. The updater hands the signed manifest to the hub, and
`attest_from_handoff` (`crates/hideout-supervisor/src/attest.rs`) keeps a module
grant across the update only if the installed program at `run[0]` hashes to it (a
mismatch is refused; see `crates/hideout-supervisor/tests/attest_update.rs`).
Older manifests without the field still work, with only the version rule
applied. `--exe-sha256` is optional for a manual build and rejected when
malformed; `crates/foxglove-update/tests/manifest_cli.rs` covers both.

Unknown JSON fields are ignored. To build and sign manually, run the signing
binary with `manifest --version 1.2.3 --msi <path> --url <https-url>
--notes-file <path>`, then `sign latest.json` with the secret in the environment.
The manifest command calculates SHA-256, size and the current RFC3339 timestamp.
The app verifies the signature before trusting metadata, then verifies the MSI
size and hash in `%LOCALAPPDATA%\Foxglove\updates`. A copied, non-elevated app
helper waits for the app to exit and runs `msiexec /i ... /passive /norestart`
without elevation (the MSI is per user, #444). It waits for installation and restarts the installed app without
elevation. Cancellation or installation failure leaves `error.txt` for the next
startup and restarts the old install. Windows Installer handles upgrades;
settings under `%APPDATA%\Foxglove\config` are preserved. The startup preference
is `check_at_startup = true` in the `[updates]` table of `foxglove.toml`; an old `updates.ini` is imported once and renamed `*.migrated`.

Before shipping, exercise UAC acceptance/cancellation, installer failure,
interrupted download, successful upgrade/relaunch, and settings preservation on
a Windows test installation. The development sandbox cannot validate a real MSI
upgrade.

## Sparse identity for Dynamic Lighting (#179)

Windows lists an app under **Settings → Personalization → Dynamic Lighting → Background light control** only if it has package identity and declares the `com.microsoft.windows.lighting` app extension. Scout's #178 settled the approach: keep the MSI and add a signed sparse package with no payload.

None of this is on by default. Ordinary builds and MSIs don't change: `FOXGLOVE_SPARSE_IDENTITY` stays off until the signing identity exists, in the repo, in CI and on any PC without `[identity] sparse = true` in its `tools/local.toml` (see Dev builds below).

**Pieces**
- **`app/packaging/identity/`:**
  - `AppxManifest.xml`: `AllowExternalContent`, mediumIL, `win32App`, the lighting app extension, `AppListEntry="none"`, architecture `neutral` (Microsoft's sparse template). Capabilities: `runFullTrust`, `unvirtualizedResources` and `userNotificationListener` (below).
  - Logos in `Assets\`. The manifest's logo paths resolve in the **external location**, the exe's folder, so the logos ship there too: the MSI's `IdentityLogos` component, or `pack-identity.ps1 -Stage <exe folder>` for a dev build. Without them Settings may show a blank icon (Foxglove logs which are missing when it registers).
  - `msix.xml`: the `<msix>` element tying the exe to the package.
- **Build:** `FOXGLOVE_SPARSE_IDENTITY=1 cargo build --release --manifest-path app/Cargo.toml` adds that element to the application manifest (`app/build.rs`) and turns on registration (`app/src/foxglove/identity.rs`). Without the variable, a `--release` build takes `[identity] sparse` / `publisher` from the machine's `tools/local.toml` (found as `scripts/local_config.py` finds it), else off; debug and test builds ignore local.toml, so `check.ps1` on that PC tests the same app as everywhere else; the precedence is in `app/src/foxglove/identity_build.rs` and its tests. Every `--release` build without identity prints one `cargo:warning` saying so, so a dropped identity shows.
- **Package:** `scripts\pack-identity.ps1` builds `target\identity\foxglove-identity.msix` (`-Out <folder>` elsewhere). `-Thumbprint <sha1>` signs it. `-Stage <exe folder>` copies the msix and `Assets\` next to the exe. The gate packs it unsigned when the Windows SDK is installed (`scripts/test_identity_package.py`; schema only, nothing signed or registered).
- **Installer:** `cargo wix -C -dSparseIdentity=<path to signed msix>` installs it and the logos next to the exe. It also adds an uninstall step, `foxglove.exe --unregister-identity`, which runs **as the user** (`Impersonate="yes"`, per-user MSI, #444) and removes the package for that user only; the package was registered per user. A major upgrade doesn't run that step, so the registration survives. In-place auto-updates keep the same folder and the same embedded manifest, so they keep the identity.
- **MSI integration (#179):** behind the same flag. `app.yml`'s manual run has a `sparse_identity` input that, after the plain artifact, rebuilds the exe with `FOXGLOVE_SPARSE_IDENTITY=1`, packs the (unsigned) package and builds `foxglove-x64-identity.msi` with `-dSparseIdentity`, uploaded only as the `foxglove-windows-identity-test` artifact, never a release. `scripts/test_wix_identity.py` checks the WiX variant's structure in the gate (both components and the uninstall step only under `SparseIdentity`, every logo shipped, the step impersonated, deferred and skipped on upgrades). **The release MSI ships without identity until public signing exists (#383).**
  - Install: the msix and `Assets\` land next to the exe; Foxglove registers at its first unelevated start and relaunches once.
  - Major upgrade (and the in-app updater, #65, which runs the newer MSI in the same folder): the uninstall step is skipped (`NOT UPGRADINGPRODUCTCODE`), so the registration and the user's Background light control order stay. When the new MSI ships a newer package version, Foxglove registers it again at its next start (`identity::needs_update`), in place, and relaunches once.
  - Uninstall: `foxglove.exe --unregister-identity` as the user removes the package before the files go.
  - Still to run on a Windows test account with a trusted dev cert (no LampArray needed): install → listed under Background light control with its icon; upgrade → still listed, same order; uninstall → gone.
- **Registration:**
  - On an unelevated start without identity, Foxglove registers the msix for the user (`AddPackageByUriAsync` with the install folder as `ExternalLocationUri`). A run with `FOXGLOVE_CONFIG_DIR` (tests, the Test lab) never registers.
  - Identity applies only to processes started after that, so Foxglove then **starts itself again once**: the lights, panel and art go back as on Quit, the single-instance guard is let go, and the copy (marked `FOXGLOVE_IDENTITY_RELAUNCHED=1`) takes over. The copy never relaunches, so a registration that gives no identity (another folder, a build without the flag) can't loop; it logs and carries on.
  - Failures are logged and Foxglove carries on without identity. Foreground-only Dynamic Lighting control needs no identity.
- **Version rule:** Windows refuses to register the same version with other contents (0x80073CF9). Every change to `AppxManifest.xml` or the logos bumps its `Version` and `identity::VERSION` (a test checks they agree). A dev re-registration of the same version needs the old one removed first (`scripts\dev-identity.ps1 undo`).
- **Notifications with identity (#507):** a packaged process reads notifications only with the `userNotificationListener` capability, and Windows then decides per app (it starts at "not asked"; the desktop-apps switch no longer applies). So the manifest declares it, Foxglove appears under Settings → Privacy & security → Notifications, and the Notifications card offers **Allow Foxglove**, which asks Windows on that click only. The arrival event works with identity; any refusal still falls back to the folder watch. Both paths have tests (`notify_windows`).
- **Dev builds (app-main rebuilds):** a dev registration points the external location at the build's folder, e.g. `foxglove\app\target\release`. Once it is registered, every rebuild of that exe needs identity, or the new exe has no `<msix>` element and runs without it (Windows' background order then skips it; the identity health row says so). **On a PC with a registered dev identity, `tools/local.toml` says so once** and every rebuild there keeps identity without any variable:

  ```toml
  [identity]
  sparse = true
  publisher = "CN=Foxglove Dev, O=BanditF"
  ```

  On-call adds those lines to the workspace's `tools\local.toml` (next to the main checkout) after the user's `dev-identity.ps1 apply`, and removes them after `undo`. A file created after the last build needs one build-script rerun (`touch app/build.rs`), as only an existing local.toml is watched. **To opt out** for one build: `FOXGLOVE_SPARSE_IDENTITY=0` (any value but `1` is off; the variables always beat local.toml). Check what a build will use with `python scripts/local_config.py show`.

**Dev identity (`scripts\dev-identity.ps1`, #179):** the interim route on the user's own PC, run **only by the user, on their go**. Without arguments it prints the plan, with each step marked `[done]` or `[to do]` and the trust store it will use, and changes nothing. `apply` (asks first unless `-Yes`) looks at each step first and **does only the missing ones**, so a rerun after a failure, or after the same steps done by hand, resumes; when nothing is missing it says "Nothing to do" and changes nothing (no question either). Steps:
1. **cert:** `New-SelfSignedCertificate` in `Cert:\CurrentUser\My`, subject `CN=Foxglove Dev, O=BanditF` (`-Publisher`), code signing only, key **not exportable**, one year. An existing one (same subject, self-signed, with its key, code signing, not expired) is **reused**, never duplicated; the thumbprint is kept in `%LOCALAPPDATA%\Foxglove\dev-identity.json` as a hint. That file is a record, not the truth: each apply writes the steps it found done there, also ones done by hand, so an older record (`done` = cert, trust, sign) is brought up to date by a rerun.
2. **trust:** its public part into `Cert:\CurrentUser\TrustedPeople` (this user only, no admin).
3. **machine** (only with `-MachineTrust`): its public part into `Cert:\LocalMachine\TrustedPeople`. Some Windows builds refuse a package trusted for the user only: `Add-AppxPackage` fails with **0x800B0109** (root not trusted), and apply then says to rerun with `-MachineTrust`. That store needs admin: in a PowerShell that isn't elevated, apply prints the exact command for an elevated one ("Run as administrator", from the user's own account, as the cert is in the user's store) and stops before changing anything.
4. **sign:** `pack-identity.ps1 -Publisher -Thumbprint -NoTimestamp -Stage <exe folder>`; done when the staged msix is signed by that cert and `Assets\` is there.
5. **register:** `Add-AppxPackage -Path <msix> -ExternalLocation <exe folder>` (default `app\target\release` of the main checkout); done when `Get-AppxPackage BanditF.Foxglove*` lists one with that publisher, however it was registered. A package of another publisher stops apply (undo first).
6. **verify:** `Get-AppxPackage BanditF.Foxglove*` with that publisher (and a note if it points at another folder).

`undo` finds every piece in the stores rather than trusting a record, so it is complete with or without the state file and after a failure part way: every `BanditF.Foxglove*` package (also one registered by hand), the staged msix and `Assets\`, the dev cert's copies in `Cert:\LocalMachine\TrustedPeople` and `Cert:\CurrentUser\TrustedPeople`, the cert and its key in `Cert:\CurrentUser\My` (matched by subject; a TrustedPeople copy has no friendly name), then the state file. Removing the machine copy needs admin: with one present and no elevation, undo prints the elevated command and changes nothing. A full undo leaves no dev cert in those three stores and no package; a second undo is a no-op. The tests (`scripts/test_dev_identity.py`) run plan, apply and undo over a fake world of stores and packages (fake operations only): resume, reuse, the 0x800B0109 hint, the admin stop and a full undo.

The exe must name the same publisher: build it with `FOXGLOVE_SPARSE_IDENTITY=1` and `FOXGLOVE_IDENTITY_PUBLISHER='CN=Foxglove Dev, O=BanditF'` (`build.rs` writes it into the `<msix>` element; `identity::PUBLISHER` reads it). `apply` checks the exe for both before changing anything. Every later rebuild of that exe needs both again: on this PC `tools/local.toml`'s `[identity]` gives them (see Dev builds above); elsewhere set both variables, or the release build's `cargo:warning` says identity is off.

**Signing (#90, #383):** Windows registers the package only with a trusted signature whose subject equals `Publisher` (now the placeholder `CN=Foxglove Placeholder`, in both manifests and `identity.rs`; a test checks they agree). Public builds wait for SignPath Foundation (#383); a dev cert made on the user's PC is the interim route (`scripts\dev-identity.ps1`, run only on the user's go). A publisher change is a new provider to Windows, so the user re-orders Background light control once.

### Dynamic Lighting controller with identity (#179)

What Foxglove does once it runs with identity (none of it runs unpackaged):
- **The keyboard's own LampArrays are held** (`app/src/foxglove/lamp_hold.rs`): over USB and over Bluetooth, which Windows lists as two devices ("Eyelash Corne 1" and "2"), for as long as Foxglove runs, and never written. Away and lock keep them; **Pause lets them go**, as scenes do (pause is hands off, so Windows' order decides meanwhile), and resuming holds them again. A device no listed controller holds goes to Windows' own controller, which takes the keyboard's lights and the firmware then refuses the host link. Quit lets them go, so Windows hands each to the next controller. The holds follow events only: a keyboard connect and the Lights worker's scan reopen them, and `AvailabilityChanged` updates who has each.
- **H1, to be measured:** a hold without writes, by the controller ranked first, keeps Windows out and leaves the keyboard on its host link. The lab case `dl-hold-keeps-windows-out` (`tests/hil/dl-hold.toml`, manual, On-call) reads the firmware's LampArray take-over counter and owner byte (LAMP_PARTS bytes 12-23) for two minutes while Foxglove holds them from the background.
- **Fallback if H1 fails** (the case FAILs): Foxglove draws the keyboard through Windows, the #749 b path (`lights_owner::through_windows`, the scene output's keyboard LampArray), and those writes go **only to the transport the host link uses now** (`lamp_hold::draw_on`); the other transport stays held, unwritten. This is already wired: when the firmware reports a LampArray owner, the existing path takes over.
- **Foxglove recognises its own hold:** an owner byte naming a LampArray transport Foxglove holds, with Windows' leave to drive it, is "Foxglove, through Windows Dynamic Lighting" (or the running scene), never the amber "Windows holds the keyboard's lights".
- **What the user sees:** while Windows Dynamic Lighting (not Foxglove's own hold) has the keyboard's lights and nothing waits for them, the Lights page's Keyboard card shows a quiet bar, "Windows Dynamic Lighting is controlling this keyboard", with **Open Dynamic Lighting settings** (`ms-settings:personalization-lighting`); with identity its sentence says to drag Foxglove to the top of Background light control and check both keyboard device pages. A waiting scene keeps the amber bar. The Keyboard health view has a "Dynamic Lighting identity" row (OK with identity; WARN when the package is next to the exe but this copy has none, or the exe was rebuilt without the flag), one row per keyboard LampArray transport Foxglove holds (WARN when another controller ranks first for it), and after a flash a WARN "Lights owner after the flash" when Windows took the lights that it didn't have before (with a notification). **The app never writes the Windows setting.** On-call: after each batched flash, read the health view (or `foxglove-lab health`) for that row.
- **Every other LampArray (the G502, any Dynamic Lighting device)** follows the running scene as before; between scenes the Lights worker gives a device Windows hands to Foxglove its colours, and as the background controller one it never set gets its resting look (saved colours, else white), so none is left dark or as another controller left it.

### Checking a built MSI offline

`python scripts/msi_tables.py <file.msi> --product hideout|foxglove` opens the MSI read-only through
msi.dll and checks its tables: UpgradeCode and version, the upgrade row and the downgrade block,
per-user scope (HKCU only, nothing under Program Files), no Run value or Startup shortcut, only the
expected files, and that uninstall removes the folders and runs the autostart cleanup as the user
before the files go (and not on an upgrade). It installs nothing and opens no window. It proves what
the package declares, not that Windows runs it correctly. `app.yml` runs it on the Foxglove MSI and
`scripts/build-hideout-installer.ps1` on the Hideout one; `scripts/test_msi_tables.py` tests the
checker on fixture databases (no WiX needed) in the gate.
