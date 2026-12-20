# The gate for the desktop side: lint and tests for crates/ and app/. Run it before pushing:
#   powershell -File scripts\check.ps1
# GitHub's Rust and app workflows only run by hand (Actions tab) for a Linux check or an exe.
$ErrorActionPreference = 'Stop'

# Seconds per stage, printed at the end (also when a stage fails) so the slow ones show in every gate log.
$script:Timings = [System.Collections.Generic.List[object]]::new()
function Step($name, [scriptblock]$command) {
    Write-Host "== $name" -ForegroundColor Cyan
    $clock = [Diagnostics.Stopwatch]::StartNew()
    try {
        & $command
        if ($LASTEXITCODE) { throw "$name failed" }
    } finally {
        $script:Timings.Add([pscustomobject]@{ Stage = $name; Seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1) })
    }
}

# The most one test run may take before its process tree is killed and the stage fails (#2093):
# generous for a busy machine, and FOXGLOVE_TEST_LIMIT_S replaces it. Each run is built first
# (--no-run), so compiling does not count. libtest names a slow test itself, after 60 seconds.
$testLimit = 1800
. "$PSScriptRoot\build-slot.ps1"
Push-Location (Split-Path -Parent $PSScriptRoot)
# One of the two cargo build slots for the whole gate, at about half the cores (#347).
$slot = $null
# The cargo slot is taken at the first cargo step, not at the start: the python, ops, relay-sim
# and node steps before it need no build capacity, and holding a slot through them queues
# other gates for nothing.
function Get-CargoSlot {
    if ($script:slot) { return }
    $queue = [Diagnostics.Stopwatch]::StartNew()
    $script:slot = Enter-BuildSlot
    $script:Timings.Add([pscustomobject]@{ Stage = '(waited for a cargo slot)'; Seconds = [math]::Round($queue.Elapsed.TotalSeconds, 1) })
}
# A change of only Markdown files and scripts/**/*.py cannot move the Rust or firmware results (the
# Rust sources include docs/ and scripts/ files only as .json/.jsonl fixtures), so those steps are
# skipped; the python and ops tests still run. FOXGLOVE_FULL_GATE=1 forces every step.
function Test-RustRelevant {
    if ($env:FOXGLOVE_FULL_GATE) { return $true }
    $base = (git merge-base HEAD origin/main 2>$null)
    if (-not $base) { return $true }
    $changed = @(git diff --name-only "$base" HEAD) + @(git diff --name-only HEAD) + @(git ls-files --others --exclude-standard)
    $changed = @($changed | Where-Object { $_ })
    if (-not $changed.Count) { return $true }
    $other = @($changed | Where-Object { $_ -notmatch '\.md$' -and $_ -notmatch '^scripts/.*\.py$' })
    return ($other.Count -gt 0)
}
# cargo-nextest (OPTIONAL: when absent, e.g. Defender quarantined it, check.ps1 falls back to plain cargo test), or $null: on PATH, else _tools\perf-bin\bin (or worktrees\_tools\perf-bin\bin) in this
# checkout's parent folders, so every worktree finds the one copy the machine has.
function Find-Nextest {
    $onPath = Get-Command cargo-nextest -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    $dir = Split-Path -Parent $PSScriptRoot
    for ($i = 0; $i -lt 4 -and $dir; $i++) {
        $dir = Split-Path -Parent $dir
        foreach ($sub in '_tools\perf-bin\bin', 'worktrees\_tools\perf-bin\bin') {
            $exe = if ($dir) { Join-Path $dir "$sub\cargo-nextest.exe" }
            if ($exe -and (Test-Path $exe)) { return $exe }
        }
    }
    $null
}
# No error dialog on the user's desktop from anything the gate starts (#2093): the gate's own error mode is
# SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX, which every child (python, cargo,
# nextest, each test exe and what it starts) inherits. A test exe that crashes, or can't find a DLL, then ends
# with its code and shows no "stopped working" or "missing DLL" box that would take the focus from a game.
# Bound through reflection: Add-Type would start csc.exe.
function Set-QuietErrorMode {
    $name = New-Object Reflection.AssemblyName 'GateErrorMode'
    $asm = [AppDomain]::CurrentDomain.DefineDynamicAssembly($name, [Reflection.Emit.AssemblyBuilderAccess]::Run)
    $type = $asm.DefineDynamicModule('GateErrorMode').DefineType('GateErrorMode.Native', 'Public, Class')
    $m = $type.DefinePInvokeMethod('SetErrorMode', 'kernel32.dll', [Reflection.MethodAttributes]'Public, Static, PinvokeImpl',
        [Reflection.CallingConventions]::Standard, [uint32], [Type[]]@([uint32]),
        [Runtime.InteropServices.CallingConvention]::Winapi, [Runtime.InteropServices.CharSet]::Auto)
    # Without PreserveSig the call is made with a COM-style signature and changes nothing.
    $m.SetImplementationFlags('PreserveSig')
    $native = $type.CreateType()
    $quiet = [uint32]0x8003
    $before = $native::SetErrorMode($quiet)
    $null = $native::SetErrorMode([uint32]($before -bor $quiet))
}
try { Set-QuietErrorMode } catch { Write-Warning "could not set the quiet error mode: $_" }
try {
    $start = Get-Date
    $rustRelevant = Test-RustRelevant
    if (-not $rustRelevant) { Write-Host 'Docs/python-only change: Rust, firmware and node steps skipped (FOXGLOVE_FULL_GATE=1 runs them).' -ForegroundColor Yellow }
    # Safety (2026-11-20): the gate never opens a window. Tests that would are #[ignore]d and only run on
    # purpose (cargo test -- --ignored, FOXGLOVE_QUIET_DESKTOP=1, quiet desktop); this gate never passes
    # --ignored / --include-ignored, and clears the opt-in variable so a stray shell setting cannot arm them.
    Remove-Item Env:FOXGLOVE_QUIET_DESKTOP -ErrorAction SilentlyContinue
    # Source lint, runs first and needs no build: no test may create a window, take focus or start a visible
    # console unless it is #[ignore]d or vetted in scripts/window_tests_allowlist.txt.
    Step 'lint: no window-creating tests' { python scripts/check_window_tests.py --self-test; if (!$LASTEXITCODE) { python scripts/check_window_tests.py } }
    # Source lint: every Command::new in crates/ and app/ sets CREATE_NO_WINDOW (or is vetted in the script's
    # allow list), so a run without a console never pops a window per console child and steals focus.
    Step 'lint: no console window from child processes' { python scripts/check_no_console.py --self-test; if (!$LASTEXITCODE) { python scripts/check_no_console.py } }
    # Source lint (#1655): popup-kit windows are shown only with no-activate calls; a popup never takes focus.
    Step 'lint: popups never take focus' { python scripts/check_popup_focus.py --self-test; if (!$LASTEXITCODE) { python scripts/check_popup_focus.py } }
    # Source lint (#1526): a volume or mute write is named only in the guarded files (a lab or test run
    # never changes the PC's real audio); every .rs file, recursively.
    Step 'lint: audio writes only behind the guard' { python scripts/check_audio_writes.py --self-test; if (!$LASTEXITCODE) { python scripts/check_audio_writes.py } }
    # A lab or test run opens no real keyboard or light it wasn't given, and every switch the sources read
    # is in a list of scripts/lab/lab_env.py (#1528).
    Step 'lint: device opens only behind the guard' { python scripts/check_lab_reach.py --self-test; if (!$LASTEXITCODE) { python scripts/check_lab_reach.py } }
    # No tracked file names a real person's folder under C:\Users (#1839); made-up names only.
    Step 'lint: no personal user folders' { python scripts/check_personal_paths.py --self-test; if (!$LASTEXITCODE) { python scripts/check_personal_paths.py } }
    Step 'scripts: python tests' { python -m unittest discover -s scripts -p "test_*.py" }
    # scripts/lab is not a package, so the step above never reaches its tests. They get APPDATA and
    # LOCALAPPDATA in a temp folder of this run: no lab test reads or writes the user's settings there.
    # On-call's switches (FOXGLOVE_APP_OK, every FOXGLOVE_LAB_REAL_*) are cleared for the step, so a gate
    # started from a lab shell launches and reaches nothing more. All of it is given back after.
    Step 'scripts: lab python tests' {
        $saved = $env:APPDATA, $env:LOCALAPPDATA
        $switches = @(Get-ChildItem Env: | Where-Object { $_.Name -eq 'FOXGLOVE_APP_OK' -or $_.Name -like 'FOXGLOVE_LAB_REAL_*' })
        $scratch = Join-Path ([IO.Path]::GetTempPath()) "foxglove-gate-appdata-$PID"
        try {
            foreach ($s in $switches) { Remove-Item -LiteralPath "Env:$($s.Name)" }
            $env:APPDATA = "$scratch\Roaming"
            $env:LOCALAPPDATA = "$scratch\Local"
            python -m unittest discover -s scripts/lab -p "test_*.py"
        } finally {
            $env:APPDATA, $env:LOCALAPPDATA = $saved
            foreach ($s in $switches) { Set-Item -LiteralPath "Env:$($s.Name)" -Value $s.Value }
            Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
    # The recurring ops scripts (#949) on fake inputs; window-free, no network.
    Step 'scripts: ops tests' { powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ops/test-ops.ps1 }
    # On-call's ComfyUI install script (G4a) on a fake zip and a fake uv: dry run, refusals, hash check, extract guard, kept folders; no network.
    Step 'scripts: comfyui-install tests' { powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ops/test-comfyui-install.ps1 }
    # The UIA tree dump's pure parts (#1376): JSON shape, expectation matching; never reads a window.
    Step 'scripts: uia_tree self-test' { powershell -NoProfile -ExecutionPolicy Bypass -File scripts/lab/uia_tree.ps1 -SelfTest }
    # The UIA event counter's pure parts (#1376, #1050): parsing and counting; subscribes to nothing.
    Step 'scripts: uia_events self-test' { powershell -NoProfile -ExecutionPolicy Bypass -File scripts/lab/uia_events.ps1 -SelfTest }
    Step 'scripts: stall-watch tests' { powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ops/test-stall-watch.ps1 }
Step 'scripts: demo-up tests' { powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ops/test-demo-up.ps1 }
    Step 'scripts: dev copy-in tests' { powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ops/test-dev-copy-in.ps1 }
    Step 'scripts: hideout deploy tests' { powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ops/test-deploy-hideout.ps1 }
    # The Workbench "done" lab script (A3 S6) on fakes: launches nothing, stops nothing.
    Step 'scripts: workbench-done tests' { powershell -NoProfile -ExecutionPolicy Bypass -File scripts/lab/test-workbench-done.ps1 }
    # Functions over 120 lines and files over 1,500 lines, listed as warnings; never fails.
    Step 'size budget' { python scripts/size_budget.py }
    if ($rustRelevant) {
        # The left's art relay against a fake split link (tests/relay-sim, #618); CI runs it with gcc.
        if (Test-Path "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe") {
            Step 'firmware: relay-sim' { powershell -ExecutionPolicy Bypass -File tests/relay-sim/build.ps1 -Log 1 }
            # A held mouse button is let go on the old output when the output changes (#2093).
            Step 'firmware: endpoint-release' { powershell -NoProfile -ExecutionPolicy Bypass -File tests/endpoint-release/build.ps1 }
        } else { Write-Warning 'firmware: relay-sim: no MSVC (vswhere) found, skipped; CI runs it' }
        # The SignalRGB plugin's packets, and the receiver test's recording of them (#331).
        if (Get-Command node -ErrorAction SilentlyContinue) {
            Step 'signalrgb: packets' { node integrations/signalrgb/test.mjs; if (!$LASTEXITCODE) { node integrations/signalrgb/record-packets.mjs --check } }
        } else { Write-Warning 'signalrgb: node not found, skipped' }
        # rustfmt (default style) on the crates and Foxglove's app code. KeyPeek's upstream files in
        # app/ are left as upstream has them, so subtree syncs stay clean. Fix with the same commands
        # without --check.
        Step 'format' {
            Get-CargoSlot
            cargo fmt --all --check
            if (!$LASTEXITCODE) { rustfmt --check --edition 2021 (Get-ChildItem -Recurse app/src/foxglove -Filter *.rs).FullName }
        }
        # Licences, advisories, banned sources (deny.toml for the MIT crates, app/deny.toml for the
        # GPL app). Needs cargo-deny: cargo install --locked cargo-deny
        Step 'licences and advisories' {
            if (-not (Get-Command cargo-deny -ErrorAction SilentlyContinue)) { throw 'cargo-deny is not installed: cargo install --locked cargo-deny' }
            cargo deny --log-level error check
            if (!$LASTEXITCODE) { cargo deny --log-level error --manifest-path app/Cargo.toml check }
        }
        # The Hideout hub (hideout-shell, hideout; #932) is MIT and clean-room (contract §11): every
        # package in its graph has a permissive licence, and no path dependency points under app/.
        Step 'hub: dependency licences' { python scripts/check_hub_deps.py }
        Step 'crates: clippy' { cargo clippy --workspace --all-targets -- -D warnings }
        # The janitor's weekly run of the stage below, and its from-review issue (#1831), on fakes: no cargo, no gh.
        Step 'scripts: janitor feature-off tests' { powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ops/test-janitor-feature-off.ps1 }
        # The hub built without the `lab-switches` feature (scripts/hub-feature-off.ps1, ~2-6 min) runs only
        # when the diff touches code that feature gates (scripts/feature_off_filter.py has the rule), and
        # every week in the janitor (#1831). One line says which, and why.
        $featureOff = (python scripts/feature_off_filter.py | Select-Object -Last 1)
        Write-Host "hub: build without lab switches: $featureOff" -ForegroundColor Yellow
        if ($featureOff -notlike 'SKIP:*') {  # a filter that failed runs the stage
            Step 'hub: build without lab switches' { & "$PSScriptRoot\hub-feature-off.ps1" }
        }
        # cargo-nextest runs each test in its own process (about 90 s faster than cargo test on the
        # crates); without it, plain cargo test. nextest skips doc tests, so those run on their own.
        Step 'crates: tests' {
            $nextest = Find-Nextest
            if ($nextest) {
                Write-Host "crates: tests run with cargo nextest ($nextest)"
                $path = $env:PATH
                $env:PATH = "$(Split-Path -Parent $nextest);$path"
                try {
                    cargo nextest run --workspace --no-run
                    if (!$LASTEXITCODE) { python scripts/run_limited.py $testLimit cargo nextest run --workspace }
                    if (!$LASTEXITCODE) { python scripts/run_limited.py $testLimit cargo test --workspace --doc }
                } finally { $env:PATH = $path }
            } else {
                Write-Host 'crates: tests run with cargo test (cargo-nextest is optional and was not found; cargo install cargo-nextest --locked)'
                cargo test --workspace --no-run
                if (!$LASTEXITCODE) { python scripts/run_limited.py $testLimit cargo test --workspace }
            }
        }
        # The Workbench's ACP client (step 3) is its own workspace (its ACP crate turns on
        # serde_json's preserve_order; see the root Cargo.toml), with the Workbench's crate
        # (hideout-workbench) as a member: format, licences and advisories with the root deny.toml,
        # clippy and the window-free tests of both (the fake ACP agent, hidden, in a job).
        # Its tests reject words like 'acp' in what they show and cap some lines' length, scratch
        # paths included, so with no CARGO_TARGET_DIR it builds in the short target\wb, not in
        # crates\hideout-acp\target.
        Step 'workbench: ACP client' {
            $acp = '--manifest-path', 'crates/hideout-acp/Cargo.toml'
            $targetWas = $env:CARGO_TARGET_DIR
            if (-not $targetWas) { $env:CARGO_TARGET_DIR = Join-Path (Get-Location).Path 'target\wb' }
            try {
                cargo fmt @acp --all --check
                if (!$LASTEXITCODE) { cargo deny --log-level error @acp --workspace --config deny.toml check }
                if (!$LASTEXITCODE) { cargo clippy @acp --workspace --all-targets -- -D warnings }
                if (!$LASTEXITCODE) { cargo test @acp --workspace --no-run }
                if (!$LASTEXITCODE) { python scripts/run_limited.py $testLimit cargo test @acp --workspace }
            } finally { $env:CARGO_TARGET_DIR = $targetWas }
        }
        # The catalog signer (#785) is behind a feature the app never turns on.
        Step 'plugin-trust signer' { cargo clippy -p foxglove-plugin-trust --features sign --all-targets -- -D warnings; if (!$LASTEXITCODE) { cargo test -p foxglove-plugin-trust --features sign --no-run }; if (!$LASTEXITCODE) { python scripts/run_limited.py $testLimit cargo test -p foxglove-plugin-trust --features sign } }
        Step 'foxglove-link without hidapi' { cargo build -p foxglove-link --no-default-features }
        Step 'foxglove-link Devices device' { cargo clippy -p foxglove-link --features devices --all-targets -- -D warnings; if (!$LASTEXITCODE) { cargo test -p foxglove-link --features devices --no-run }; if (!$LASTEXITCODE) { python scripts/run_limited.py $testLimit cargo test -p foxglove-link --features devices } }
        # The runtime accesskit_windows and eframe must be the vendored, patched copies (#1376): a
        # dependency bump to another accesskit_windows would silently drop the [patch] and bring the
        # atom-table crash back.
        Step 'app: vendored patches are the ones built' {
            foreach ($c in 'accesskit_windows', 'eframe') {
                $t = @(cargo tree --manifest-path app/Cargo.toml --locked --offline -e normal --target x86_64-pc-windows-msvc -i $c)
                if ($LASTEXITCODE) { throw "cargo tree -i $c failed" }
                $heads = @($t | Where-Object { $_ -match '^[a-z_0-9-]+ v[0-9]' })
                if ($heads.Count -ne 1 -or $heads[0] -notmatch ('app.vendor.' + $c)) {
                    Write-Host "$c is not the single vendored copy: $($heads -join ' | ')"
                    throw "$c is not the vendored copy"
                }
            }
        }
        # The same for the hub's copies (#1381): root [patch.crates-io], vendor\ at the repo root.
        Step 'hub: vendored patches are the ones built' {
            foreach ($c in 'accesskit_windows', 'eframe') {
                $t = @(cargo tree --locked --offline -e normal --target x86_64-pc-windows-msvc -p hideout-shell -i $c)
                if ($LASTEXITCODE) { throw "cargo tree -i $c failed" }
                $heads = @($t | Where-Object { $_ -match '^[a-z_0-9-]+ v[0-9]' })
                if ($heads.Count -ne 1 -or $heads[0] -notmatch ('(?<!app.)vendor.' + $c)) {
                    Write-Host "$c is not the single vendored copy: $($heads -join ' | ')"
                    throw "$c is not the vendored copy"
                }
            }
        }
        Step 'app: clippy' { cargo clippy --manifest-path app/Cargo.toml --all-targets -- -D warnings }
        # The lab build (the `lab-hooks` feature, #1449; never released): it compiles warning-free,
        # and the tests that can differ there pass. Before the tests below, so the last debug build
        # in the target folder is the everyday one.
        Step 'app: lab build' {
            $on = '--manifest-path', 'app/Cargo.toml', '--features', 'lab-hooks'
            cargo clippy @on --all-targets -- -D warnings
            if (!$LASTEXITCODE) { cargo test @on --no-run }
            if (!$LASTEXITCODE) { python scripts/run_limited.py $testLimit cargo test @on -- pipe_run build_mark only_a_lab_run }
        }
        Step 'app: tests' {
            cargo test --manifest-path app/Cargo.toml --no-run
            if (!$LASTEXITCODE) { python scripts/run_limited.py $testLimit cargo test --manifest-path app/Cargo.toml }
        }
    }
    Write-Host ("All checks passed in {0:N0} s." -f ((Get-Date) - $start).TotalSeconds) -ForegroundColor Green
    # Disk hygiene on this event, not a timer: free other worktrees' builds that are done with.
    # Best effort; it never fails the gate. FOXGLOVE_NO_CLEAN=1 skips it.
    if (-not $env:FOXGLOVE_NO_CLEAN) {
        try { & "$PSScriptRoot\clean-worktrees.ps1" -Apply }
        catch { Write-Warning "clean-worktrees: $_" }
    }
} finally {
    if ($script:Timings.Count) {
        Write-Host '== stage timings (s)' -ForegroundColor Cyan
        foreach ($t in $script:Timings) { Write-Host ('stage-time {0,7:N1}  {1}' -f $t.Seconds, $t.Stage) }
    }
    Exit-BuildSlot $slot
    Pop-Location
}
