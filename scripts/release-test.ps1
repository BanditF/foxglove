# The release gate: everything the Test lab checks before a release, in one report folder.
#   powershell -File scripts\release-test.ps1 -Firmware C:\Users\fuchs\splitkeeb\firmware-<sha>\firmware
# 1. UF2 preflight of both halves (scripts/flash, --dry-run: reads files only, never flashes).
# 2. The ZMK simulator's CI run for this commit (zmk-sim.yml, read with gh; #627's activity-relay).
# 3. How each half shows up on USB (foxglove-lab usb).
# 4. The resilience suite (tests/hil/resilience.toml, #618): it needs Foxglove quit, so a running
#    Foxglove is stopped by its exact name and started again by its path after (to the tray), only with
#    FOXGLOVE_APP_OK=1 (On-call); without it the stage is BLOCKED. It runs before the app stages,
#    once the app's processes have exited (a bounded wait on their exit, no timer), with
#    right-follows-left-activity first: its 1 s wake limit failed after the app stages and the
#    suite's own pushes and floods, and passed alone (986 ms) (#618 follow-up).
# 5. The release suite on the keyboard (foxglove-lab run --suite release), with the app started
#    again: its idle CPU case runs first and measures once the app has run 2 minutes (settle_s).
# 6. With a lab build of this tree (#1449; -LabApp, default app\target\lab\release\foxglove.exe,
#    so the app speaks this tree's API, #669) and FOXGLOVE_APP_OK=1: the app-level lab cases.
#    scripts/lab/release_art.py runs the art selects through the app (tests/hil/release-art.toml):
#    an app lets the lab tool make them with nobody clicking Allow only in a lab run of a lab build.
#    Then the stability pass's cases (scripts/lab/overlay_tray.py: #612/#620, #601/#622, #618 agent
#    controls; api_tools.py: #617/#623; lights_page.py). All launch that build on a temp
#    FOXGLOVE_CONFIG_DIR.
#    Without them the stage is BLOCKED. A -LabApp that is no file, or can't be confirmed as a lab
#    build, ends the whole gate BLOCKED before its first stage: the user's app is not touched.
#    Build the lab app from the repo root:
#      cargo build --release --manifest-path app/Cargo.toml --features lab-hooks --target-dir app/target/lab
#    The release suite (5) runs against the app the user has running.
#    A lab app touches no real device and puts nothing on the desktop without On-call's switches
#    (#1528): overlay_tray.py needs FOXGLOVE_LAB_REAL_KEYBOARD=1, FOXGLOVE_LAB_REAL_WINDOWS=1 and
#    FOXGLOVE_LAB_REAL_TRAY=1, release_art.py and lights_page.py the keyboard switch (BLOCKED
#    without them). api_tools.py runs without them, but its lighting-sync check is BLOCKED without
#    the keyboard switch and its case-zone check without FOXGLOVE_LAB_REAL_LIGHTS=1.
# 7. With -App, the release build (default: app\target\release\foxglove.exe), and FOXGLOVE_APP_OK=1:
#    scripts/lab/release_refuses.py starts it on a temp FOXGLOVE_CONFIG_DIR where nothing is
#    allowed, and a light write and an art select must both be refused (#1449). It needs no
#    real-device switch. No other stage starts that build; summary.txt names both builds.
# foxglove-lab saves the underglow (RGB_STATE) when each suite starts and puts it back when it ends,
# also after a failure or Ctrl-C (crates/foxglove-lab/src/lights.rs; two log lines: "lights saved",
# "lights restored"). On-call no longer restores the user's look by hand after a gate run (#618
# follow-up; resilience's right-relink case left 19/100/20 behind).
# After any lab run that was killed or failed, read %LOCALAPPDATA%\Foxglove\lab-restore.log and
# follow it: a lab script's case lists there each thing it left changed, with the way back. A killed
# foxglove-lab suite writes nothing there; its "lights saved" line says what the underglow was.
# 8. With -Sitting (and FOXGLOVE_APP_OK=1): the 0.2 sitting's former user steps, hands-free
#    (scripts/lab/sitting.ps1; docs/test-lab/sitting-0.2-h-i-r.md): about 25 minutes more, with
#    the PC unlocked and the user away (real clicks, the focus, the keyboard untouched).
# The 30-minute soak (scripts/lab/soak.py) is separate: it is the sitting's exit check (#618).
# It never flashes. Flash first with scripts/flash/foxglove_flash.py (the user types FLASH),
# then run this against the same firmware folder.
# Agents: add -NonInteractive (manual cases are reported BLOCKED) and -AllowApp if Foxglove runs.
# Exit 0 PASS, 1 FAIL, 2 BLOCKED (nothing failed, something couldn't run).
# The lab's key presses and tray clicks are input to Windows; foxglove-lab and labkit record them
# (%LOCALAPPDATA%\Foxglove\lab-injections.log), so the "user is working" gate before a soak
# (python scripts/lab/labkit.py idle) leaves them out (#618).
param(
    [Parameter(Mandatory)][string]$Firmware,
    [string]$Suite = 'release',
    [string]$App,
    [string]$LabApp,
    [switch]$AllowApp,
    [switch]$NonInteractive,
    [switch]$Sitting
)
$ErrorActionPreference = 'Stop'
# The lab scripts print UTF-8 (arrows in log lines): decode it as such through Tee-Object (#618).
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$env:PYTHONIOENCODING = 'utf-8'

$root = Split-Path -Parent $PSScriptRoot
# Every tool path the gate hands on is absolute (relative ones are taken from the repo root): a
# relative --lab made overlay_tray.py crash with FileNotFoundError mid-run, so its re-apply and
# relink cases never ran (#618 follow-up).
function Resolve-RepoPath([string]$Path, [string]$What, [switch]$Folder) {
    $full = if ([IO.Path]::IsPathRooted($Path)) { $Path } else { Join-Path $root $Path }
    $full = [IO.Path]::GetFullPath($full)
    $type = if ($Folder) { 'Container' } else { 'Leaf' }
    if (-not (Test-Path -LiteralPath $full -PathType $type)) {
        throw "$What ${Path}: not found ($full; relative paths are from the repo root $root)"
    }
    $full
}
$Firmware = Resolve-RepoPath $Firmware '-Firmware' -Folder
if ($App) { $App = Resolve-RepoPath $App '-App' }
else {
    $own = Join-Path $root 'app\target\release\foxglove.exe'
    if (Test-Path -LiteralPath $own -PathType Leaf) { $App = $own }
}
# The app lab cases and the sitting start a lab build (#1449): no other build gives their scripts
# what they ask for. By default the one built from this tree (#669's gate): its local API is the
# version this tree's lab and scripts speak. A lab/app pair from different trees is BLOCKED by name
# (foxglove-lab asks for the oldest API with its calls; labkit's connect ends BLOCKED on "version
# not served"), never a FAIL mid-run.
# A lab build (#1449) is never started again as the user's app. Exit 0 says it is one; when it
# can't be asked, the app is given back.
function Test-LabBuild([string]$Path) {
    try { $null = & python -I (Join-Path $root 'scripts\foxglove_build_mark.py') is-lab $Path; $LASTEXITCODE -eq 0 }
    catch { $false }
}

$named = [bool]$LabApp
$wanted = if ($named) { $LabApp } else { 'app\target\lab\release\foxglove.exe' }
try { $LabApp = Resolve-RepoPath $wanted '-LabApp' } catch { $LabApp = $null }
if ($LabApp -and -not (Test-LabBuild $LabApp)) { $LabApp = $null }
$noLabApp = "no lab build confirmed at $wanted; build it from the repo root (cargo build --release --manifest-path app/Cargo.toml --features lab-hooks --target-dir app/target/lab), check that python runs in this window, then run again"
# A -LabApp that was named and can't be used ends the gate here, before any stage touches the
# user's app. Without one named, only the stages that start a lab build are BLOCKED.
if ($named -and -not $LabApp) {
    Write-Host "RELEASE GATE: BLOCKED ($noLabApp)" -ForegroundColor Yellow
    exit 2
}

Push-Location $root
try {
    $sha = (git rev-parse --short HEAD).Trim()
    $full = (git rev-parse HEAD).Trim()
    $out = Join-Path 'lab-reports' ("{0:yyyyMMddTHHmmss}Z-{1}-release" -f (Get-Date).ToUniversalTime(), $sha)
    New-Item -ItemType Directory -Force $out | Out-Null
    $failed = @()
    $blocked = @()
    $appOk = $env:FOXGLOVE_APP_OK -eq '1'

    Write-Host '== UF2 preflight' -ForegroundColor Cyan
    python scripts/flash/foxglove_flash.py --firmware $Firmware --dry-run --json |
        Out-File -Encoding utf8 (Join-Path $out 'preflight.json')
    if ($LASTEXITCODE) { $failed += 'preflight' }
    Get-Content (Join-Path $out 'preflight.json')

    Write-Host '== ZMK simulator CI (zmk-sim.yml) for this commit' -ForegroundColor Cyan
    if (Get-Command gh -ErrorAction SilentlyContinue) {
        # gh's stderr (no network, not logged in) mustn't stop the gate: that's a BLOCKED stage.
        $json = & { $ErrorActionPreference = 'Continue'; gh run list --workflow zmk-sim.yml --commit $full --limit 5 --json conclusion,databaseId,status 2>$null }
        $runs = if ($json) { ($json -join "`n") | ConvertFrom-Json } else { @() }
        $done = @($runs | Where-Object { $_.status -eq 'completed' })
        if (-not $done) { $blocked += 'zmk-sim CI (no finished run for this commit)' }
        elseif ($done[0].conclusion -ne 'success') { $failed += "zmk-sim CI (run $($done[0].databaseId): $($done[0].conclusion))" }
        else { Write-Host "zmk-sim CI run $($done[0].databaseId): success" }
    } else { $blocked += 'zmk-sim CI (gh not installed)' }

    & "$PSScriptRoot\build-slot.ps1" cargo build -q --release -p foxglove-lab
    if ($LASTEXITCODE) { throw 'foxglove-lab did not build' }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    $lab = Resolve-RepoPath (Join-Path $target 'release\foxglove-lab.exe') 'foxglove-lab'

    Write-Host '== USB halves' -ForegroundColor Cyan
    & $lab usb | Tee-Object -FilePath (Join-Path $out 'usb.txt')
    if ($LASTEXITCODE) { $failed += 'usb' }

    Write-Host '== PC away? (lock, display)' -ForegroundColor Cyan
    # Locked or with the display off, Foxglove is away (#410, #683): it hands the Info screen back
    # and holds display changes, so left-clock-ticks and overlay_tray's display-change and hit-test
    # checks are BLOCKED by name then, never FAIL (#678). Recorded up front for On-call: run the gate
    # with the PC unlocked and its display on (scripts/keep-display-awake.ps1 or a sitting).
    & $lab away | Tee-Object -FilePath (Join-Path $out 'away.txt')

    Write-Host '== Suite resilience (Foxglove quit)' -ForegroundColor Cyan
    # Exactly the app's process name: other sessions' test binaries must never be stopped.
    $running = @(Get-Process -Name foxglove -ErrorAction SilentlyContinue | ForEach-Object { $_.Path })
    if ($running -and -not $appOk) {
        $blocked += 'suite resilience (Foxglove runs; FOXGLOVE_APP_OK=1 lets this stop and restart it)'
    } else {
        $restarted = $false
        try {
            $stopped = @()
            if ($running) {
                $procs = @(Get-Process -Name foxglove -ErrorAction SilentlyContinue)
                $stopped = @($procs | ForEach-Object { $_.Id })
                $procs | Stop-Process -Confirm:$false
                $restarted = $true
                # Quiet first: wait on the processes' exit (their HID handles close with them), on
                # their own handles (an event, bounded); the suite doesn't start while one is there.
                $procs | Wait-Process -Timeout 20 -ErrorAction SilentlyContinue
            }
            # The verdict names the process (#618): the 8fb66f8 gate said "did not exit within
            # 20 s" in the second it stopped the app (usb.txt 22:20:33Z; the Foxglove it started
            # again logged "started" at 22:20:33Z), so the wait never ran 20 s: the stopped ones had
            # exited, and what it saw was another process named foxglove that it hadn't stopped
            # (a test instance on its own FOXGLOVE_CONFIG_DIR logs to its own folder).
            $alive = @(Get-Process -Name foxglove -ErrorAction SilentlyContinue)
            $late = @($alive | Where-Object { $stopped -contains $_.Id })
            $other = @($alive | Where-Object { $stopped -notcontains $_.Id })
            $name = { param($p) "pid $($p.Id), started $(try { $p.StartTime.ToUniversalTime().ToString('HH:mm:ssZ') } catch { '?' }), $(if ($p.Path) { $p.Path } else { 'path unknown' })" }
            if ($late) {
                $blocked += "suite resilience (Foxglove did not exit within 20 s: $(($late | ForEach-Object { & $name $_ }) -join '; '))"
            } elseif ($other) {
                $blocked += "suite resilience (another process named foxglove runs, not one this gate stopped: $(($other | ForEach-Object { & $name $_ }) -join '; '); the suite needs every Foxglove quit)"
            } else {
                $rout = Join-Path $out 'resilience'
                $run = @('run', '--suite', 'tests/hil/resilience.toml', '--out', $rout)
                if ($NonInteractive) { $run += '--non-interactive' }
                & $lab @run
                # A blocked case (a GA build without test hooks, the manual replug) isn't a failure:
                # the summary names it, so On-call sees what didn't run.
                $report = Get-Content (Join-Path $rout 'report.json') -Raw | ConvertFrom-Json
                $bad = @($report.cases | Where-Object { $_.status -eq 'FAIL' } | ForEach-Object { $_.name })
                $skip = @($report.cases | Where-Object { $_.status -eq 'BLOCKED' -and -not $_.manual } | ForEach-Object { $_.name })
                if ($bad) { $failed += "suite resilience ($($bad -join ', '))" }
                if ($skip) { $blocked += "suite resilience ($($skip -join ', '))" }
            }
        } finally {
            $startedAgain = 0
            foreach ($p in ($running | Select-Object -Unique)) {
                if (Test-LabBuild $p) { Write-Host "Not starting ${p}: it is a lab build. Start your own Foxglove from the Start menu."; continue }
                # To the tray: giving the user's app back opens no window (#1528).
                Start-Process -FilePath $p -ArgumentList '--tray'
                $startedAgain++
            }
            # Only lab builds ran: no app comes back, so the summary says so, not just the console.
            if ($running -and -not $startedAgain) {
                $blocked += 'release suite (the running Foxglove was a lab build and was not started again; start your own Foxglove from the Start menu, then run again)'
            }
        }
        if ($restarted) {
            # The release suite sees the app as running only once it is up (its API, its panel),
            # and its idle CPU case must not measure the startup: one timed wait until the app
            # has run 2 minutes (the settle the solo idle run had), counted from its start.
            $young = Get-Process -Name foxglove -ErrorAction SilentlyContinue |
                Sort-Object StartTime -Descending | Select-Object -First 1
            if ($young) {
                $left = 120 - ((Get-Date) - $young.StartTime).TotalSeconds
                if ($left -gt 0) {
                    Write-Host ("Foxglove started again; settling {0:N0} s before the release suite" -f $left)
                    Start-Sleep -Milliseconds ([int]($left * 1000))
                }
            }
        }
    }

    Write-Host "== Suite $Suite" -ForegroundColor Cyan
    $run = @('run', '--suite', $Suite, '--out', $out)
    if ($AllowApp) { $run += '--allow-app' }
    if ($NonInteractive) { $run += '--non-interactive' }
    & $lab @run
    # Exit 2: nothing failed, a case couldn't run (a manual one under -NonInteractive): BLOCKED.
    if ($LASTEXITCODE -eq 2) { $blocked += "suite $Suite" } elseif ($LASTEXITCODE) { $failed += "suite $Suite" }

    Write-Host '== App lab cases (overlay, tray, re-apply, API)' -ForegroundColor Cyan
    if (-not $LabApp) { $blocked += "app lab cases ($noLabApp)" }
    elseif (-not $appOk) { $blocked += 'app lab cases (they launch the app: FOXGLOVE_APP_OK=1, On-call)' }
    else {
        $cases = @(
            @{ Name = 'release_art'; Args = @('scripts/lab/release_art.py', '--app', $LabApp, '--lab', $lab, '--out', (Join-Path $out 'release-art')) },
            @{ Name = 'overlay_tray'; Args = @('scripts/lab/overlay_tray.py', '--app', $LabApp, '--lab', $lab) },
            @{ Name = 'api_tools'; Args = @('scripts/lab/api_tools.py', '--app', $LabApp) },
            @{ Name = 'lights_page'; Args = @('scripts/lab/lights_page.py', '--app', $LabApp, '--lab', $lab) }
        )
        foreach ($c in $cases) {
            $name = $c.Name
            python @($c.Args) | Tee-Object -FilePath (Join-Path $out "$name.txt")
            if ($LASTEXITCODE -eq 2) { $blocked += $name } elseif ($LASTEXITCODE) { $failed += $name }
        }
    }

    Write-Host '== The release build refuses an app nobody allowed' -ForegroundColor Cyan
    if (-not $App) { $blocked += 'release_refuses (no release build: build it from the repo root (cargo build --release --manifest-path app/Cargo.toml) or name it with -App, then run again)' }
    elseif (-not $appOk) { $blocked += 'release_refuses (it launches the app: FOXGLOVE_APP_OK=1, On-call)' }
    else {
        python scripts/lab/release_refuses.py --release-app $App | Tee-Object -FilePath (Join-Path $out 'release_refuses.txt')
        if ($LASTEXITCODE -eq 2) { $blocked += 'release_refuses' } elseif ($LASTEXITCODE) { $failed += 'release_refuses' }
    }

    if ($Sitting) {
        # The 0.2 sitting's former user steps, hands-free (scripts/lab/sitting.ps1, #618): after
        # the gate, with the same lab build and foxglove-lab, in this report folder.
        Write-Host '== The sitting (scripts/lab/sitting.ps1)' -ForegroundColor Cyan
        if (-not $LabApp) { $blocked += "sitting ($noLabApp)" }
        elseif (-not $appOk) { $blocked += 'sitting (it launches the app and takes the focus: FOXGLOVE_APP_OK=1, On-call)' }
        else {
            & powershell -ExecutionPolicy Bypass -File "$PSScriptRoot\lab\sitting.ps1" -LabApp $LabApp -Lab $lab -Out (Join-Path $out 'sitting')
            if ($LASTEXITCODE -eq 2) { $blocked += 'sitting' } elseif ($LASTEXITCODE) { $failed += 'sitting' }
        }
    }

    $summary = if ($failed) { "RELEASE GATE: FAIL ($($failed -join ', '))" }
               elseif ($blocked) { "RELEASE GATE: BLOCKED ($($blocked -join '; '))" }
               else { 'RELEASE GATE: PASS' }
    $builds = @("release build: $(if ($App) { $App } else { 'none' })",
        "lab build: $(if ($LabApp) { $LabApp } else { 'none' })")
    @($summary, "firmware: $Firmware", "repo: $sha") + $builds + @("report: $out\report.html") |
        Out-File -Encoding utf8 (Join-Path $out 'summary.txt')
    Write-Host $summary -ForegroundColor $(if ($failed) { 'Red' } elseif ($blocked) { 'Yellow' } else { 'Green' })
    Write-Host "Report: $out\report.html"
    if ($failed) { exit 1 }
    if ($blocked) { exit 2 }
} finally {
    Pop-Location
}
