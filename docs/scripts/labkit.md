# labkit.py: shared utilities for app-level board checks

scripts/lab/labkit.py is a stdlib-only library module (no third-party dependencies) that provides helpers for Foxglove's Windows lab tests: input-injection tracking (`injections`, `injecting`, `record_injection`, `user_idle`, `require_user_idle`), temp config creation (`temp_config`), the `App` context manager that launches and restores the build under test, the `Api` client over Foxglove's local named pipe (`connect`), the `Checks` harness (PASS/FAIL/BLOCKED, exit 0/1/2), the `Windows` window inspector (ctypes), live feed parsing (`feed_messages`, `feed_art_facts`) and `restart_parity`. Its only command-line entry point is the idle gate.

Importing labkit raises `KeyError` if the APPDATA environment variable is unset (it builds the real config paths from it at import time).

## What the test app may reach

A test app is a lab run: it opens no real device and puts nothing on the user's desktop (#1519, #1528). A case asks for more with `App(..., real_keyboard=True, real_lights=True, real_mic=True, real_windows=True, real_tray=True)`, naming only what it needs. Each takes effect only when On-call also set the matching `FOXGLOVE_LAB_REAL_*=1` in the shell; `require_real_keyboard()`, `require_real_windows()` and the others print BLOCKED and exit 2 before anything is started. No switch lets a lab run show a notification or ask the published update or catalogue addresses. When the case ends, the user's own Foxglove is started again to the tray (`--tray`).

## Which app a case starts

`App` takes only a lab build (#1449): otherwise `require_lab_build` prints BLOCKED and exits 2, before the user's Foxglove is stopped. Build one from the repo root with `cargo build --release --manifest-path app/Cargo.toml --features lab-hooks --target-dir app/target/lab`; it is `app/target/lab/release/foxglove.exe` (`LAB_APP`). `connect` ends a case BLOCKED, naming every permission it asked for and wasn't given (the ones in `LAB_REFUSED` and the case's `may_refuse` aside). A case that checks what a release refuses says `App(..., release=True)` instead: it then takes only a new release build (`require_release_build`; anything else is BLOCKED the same way). `LAB_PERMISSIONS` is the same list as in `app/src/foxglove/pipe_run.rs`; `scripts/test_lab_permissions.py` holds it together with what the scripts ask for.

## The lights after a case

No case may leave the lights changed without saying so. `underglow_kept` wraps a case that changes the underglow: it needs a reading first, puts it back once the case's app is left (also after a failure or an interrupt) and reports that as a check; `restore_lights` says one line with the way back when it can't. A case that changes a light calls `lights_changing` with the way back first and `lights_put_back` after, which keeps a note per run (`%TEMP%\foxglove-lab-lights-<pid>.txt`). A case that changes the right half's picture uses `right_half_before` (reads it and notes the way back; BLOCKED when it could not be put back) and `put_right_half_back` (selects it again, and drops the note only once that call succeeds). The cases that drive the real microphone (`mic_mute.py`, and `api_tools.py` with `FOXGLOVE_LAB_REAL_MIC=1`) note its earlier mute and volume the same way (`microphone_way_back`) before the first change, and drop the note only once both read as before. The underglow counts as restored only when both halves read their earlier on or off, colour, effect and brightness; the PC writes both halves at once, so a right half that differed from the left beforehand is a FAIL that names its earlier values. A killed run restores nothing: `restore_guard.py` writes nothing to the keyboard or the microphone either, and adds each item the note holds, one a line with its way back, to `%LOCALAPPDATA%\Foxglove\lab-restore.log`; it removes the note only once the log holds all of it, and after three hours of waiting it says it stopped waiting. After any lab run that was killed or failed, read that log and follow it. `foxglove-lab run` keeps the same kind of note under its own process id and starts the same guard (no test app to stop, no app to start again); `crates/foxglove-lab/README.md` lists what it notes and what `--keep-lights` and `--keep-art` leave to the script.

## Temp folders

A lab script makes its folders under `%TEMP%` with `temp_folder(prefix)` (`temp_config` and `we_stand_in` use it); they are removed when the script ends, also after a failed check or an exception (#1540). What a failed check is read from is first copied to `lab-reports\<folder name>-kept`, laid out as it was: the app's and plugins' logs, panel dumps (`*.pbm`), `foxglove-lab` report folders, `art\kept-*.bin` and `uia-tree.json`. A case that writes other evidence there adds it to `_evidence`. Settings files are never copied, nor is any file holding a token or ticket. If a file is withheld for that, or anything cannot be read or copied, the whole folder stays and the run says where it is. A script that ends with `os._exit` calls `remove_temp_folders()` itself; a killed run leaves its folders.

## Running it from the CLI

    python scripts/lab/labkit.py idle [--min SECONDS]

The positional argument `what` is required and must be `idle` (the only choice).

The `idle` subcommand checks whether the PC has been idle long enough for a soak or typing step to proceed, leaving out input injected by the harness itself.

## Flags

| Flag | Default | Description |
|---|---|---|
| --min SECONDS | 120 | Float; seconds of user-idle time required before the gate passes |

## Exit codes

| Code | Meaning |
|---|---|
| 0 | The PC has been idle at least --min seconds (user input, harness-injected input excluded) |
| 2 BLOCKED | User had input within the threshold; prints a reason and `RESULT BLOCKED` to stdout |

## What it reads and writes

**Reads:** the injection log (the path in FOXGLOVE_LAB_INJECTIONS, else `%LOCALAPPDATA%\Foxglove\lab-injections.log`; the temp directory stands in if LOCALAPPDATA is unset), and the local user's last-input timestamp via the Windows API. As a CLI, `idle` writes no files (recording injections is done by other lab scripts through `injecting`/`record_injection`).

**Writes:** to stdout. On BLOCKED it prints two lines: one explaining why (e.g. `BLOCKED: the PC had user input 45 s ago (needs 120 s idle)`) and the status line `RESULT BLOCKED`. On success it prints `user idle: <seconds> s` (or `user idle: unknown`); when the latest input was discounted as the harness's, it appends ` (later input was the harness's: <what>)`.

## Example

    $ python scripts/lab/labkit.py idle --min 300
    user idle: 487 s (later input was the harness's: H2 Win key in the full-screen game)

    $ python scripts/lab/labkit.py idle --min 120
    BLOCKED: the PC had user input 5 s ago (needs 120 s idle)
    RESULT BLOCKED
