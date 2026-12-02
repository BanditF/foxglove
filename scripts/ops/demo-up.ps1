# MIT. Hideout demo: adopt Thicket (formerly Arete; id thicket, or the old vulpes) and Foxglove into an ISOLATED hub folder, then
# optionally start that hub. Runbook: docs/hideout-demo.md.
#
#   powershell -File scripts\ops\demo-up.ps1 -AreteModuleDir <folder> -HideoutExe <hideout.exe> -FoxgloveExe <foxglove.exe>
#       DRY RUN (default): prints the plan and the checks; writes nothing, runs nothing.
#   ... -Adopt    registers the two modules in the demo folder (`hideout.exe --adopt`: no window, starts nothing).
#   ... -Launch   does -Adopt, then starts the demo hub. This is the only switch that starts anything.
#       The demo's Foxglove is a lab run (its own data folder), which puts no window on the desktop on
#       its own: -Launch asks for the demo's windows (FOXGLOVE_LAB_REAL_WINDOWS=1, child processes only).
#       It still shows no notification and asks no published update or catalogue address (#1528).
#   ... -Rollback [-Launch]  stops the demo hub, then (with -Launch) starts -FoxgloveExe with NO arguments and no demo
#       environment: Foxglove on its own, as today. Touches no data (the demo folder stays unless -Clean).
#   A lab build of Foxglove (#1449: for tests only) is refused, for the demo and for -Rollback's restart
#   (scripts\foxglove_build_mark.py reads the file, without running it; python on PATH).
#   Foxglove's exe: every build is copied into ONE fixed app folder, <DemoHome>\apps\foxglove\foxglove.exe, and that
#   path is what gets adopted, so the path stays the same across rebuilds (Hideout's Keep-my-OK switch binds to it).
#   If the hub already has Foxglove registered at another path, the script reports it and re-adopts (hub not running)
#   or prints the exact manual step (hub running); it never leaves the hub on an older build quietly.
#   ... -SensorsExe <sensors.exe>  places the PC sensors app (org.foxglove.sensors) NEXT TO the hideout.exe this script
#       uses: sensors.exe and the repo's crates/sensors/module.toml (unchanged, kind = service) go to
#       <folder of that hideout.exe>\apps\sensors\. Nothing is adopted: the hub's Found card offers it (Add, then Allow).
#   ... -Down     stops only the demo hub (by its pid file); with -Clean also deletes the demo folder (and, given
#       -HideoutExe, the apps\sensors folder this script placed next to it).
#
# Isolation: HIDEOUT_CONFIG_DIR (the hub's files) and FOXGLOVE_CONFIG_DIR (Foxglove's data) are set to
# folders under -DemoHome for the child processes only; the user's real Hideout/Foxglove folders are
# refused as -DemoHome and never read or written.
param(
    [string]$AreteModuleDir,            # folder holding Thicket's module.toml (run[0] = this PC's thicket.exe)
    [string]$AreteExe,                  # optional: thicket.exe; the demo copy of module.toml gets it as run[0]
    [string]$HideoutExe,
    [string]$FoxgloveExe,               # a foxglove.exe of THIS build (its version goes into the manifest)
    [string]$FoxgloveVersion,           # default: app/Cargo.toml's version
    [string]$SensorsExe,                # optional: a sensors.exe of this build; placed beside the hideout.exe (not adopted)
    [string]$DemoHome,                  # default: %TEMP%\hideout-demo
    [switch]$Adopt,
    [switch]$Launch,
    [switch]$Down,
    [switch]$Rollback,                  # one step back to standalone Foxglove: stop the demo hub; with -Launch start foxglove.exe plain
    [switch]$Clean
)
$ErrorActionPreference = 'Stop'
$script:Root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. (Join-Path $PSScriptRoot 'ops-common.ps1')   # Start-Hidden: a started exe (or a test's .cmd mock) gets no console window

function Get-DemoHome([string]$Requested) {
    $h = if ($Requested) { $Requested } else { Join-Path ([IO.Path]::GetTempPath()) 'hideout-demo' }
    $h = [IO.Path]::GetFullPath($h).TrimEnd('\')
    foreach ($base in $env:LOCALAPPDATA, $env:APPDATA) {
        if (-not $base) { continue }
        foreach ($name in 'Hideout', 'Foxglove') {
            $r = [IO.Path]::GetFullPath($base).TrimEnd('\') + '\' + $name
            if ($h -ieq $r -or $h.StartsWith($r + '\', [StringComparison]::OrdinalIgnoreCase)) {
                throw "refusing -DemoHome '$h': it is the user's real $name folder"
            }
        }
    }
    $h
}

# `run[0]` of a manifest's text (the first string of the `run = [...]` line), or $null.
function Get-RunExe([string]$Text) {
    $m = [regex]::Match($Text, '(?m)^\s*run\s*=\s*\[\s*(?:"((?:[^"\\]|\\.)*)"|''([^'']*)'')')
    if (-not $m.Success) { return $null }
    if ($m.Groups[1].Success) { return ($m.Groups[1].Value -replace '\\\\', '\') }
    $m.Groups[2].Value
}

function Get-ManifestVersion([string]$Text) {
    $m = [regex]::Match($Text, '(?m)^\s*version\s*=\s*"([^"]+)"')
    if ($m.Success) { $m.Groups[1].Value } else { $null }
}

# Foxglove's manifest for this PC: the repo's template with @VERSION@ and @EXE@ filled (as hub_link::manifest does).
function New-FoxgloveManifest([string]$Template, [string]$Version, [string]$Exe) {
    $Template.Replace('@VERSION@', $Version).Replace('@EXE@', $Exe.Replace('\', '\\'))
}

# The top-level `id` of a manifest's text (the first `id = "..."` before any table), or $null.
function Get-ManifestId([string]$Text) {
    $top = [regex]::Split($Text, '(?m)^\s*\[')[0]
    $m = [regex]::Match($top, '(?m)^\s*id\s*=\s*"([^"]+)"')
    if ($m.Success) { $m.Groups[1].Value } else { $null }
}

# Thicket's manifest with run[0] replaced by a real exe; the rest is kept as given.
function Set-AreteRun([string]$Text, [string]$Exe) {
    $q = $Exe.Replace('\', '/')
    [regex]::Replace($Text, '(?m)^(\s*run\s*=\s*\[\s*)"[^"]*"', { param($m) $m.Groups[1].Value + '"' + $q + '"' })
}

# Copies a build into its fixed app folder (skipped when it is that file or identical). $false when it could not.
function Copy-Build([string]$From, [string]$To) {
    if (Test-SamePath $From $To) { return $true }
    New-Item -ItemType Directory -Force (Split-Path $To) | Out-Null
    if ((Test-Path $To) -and ((Get-FileHash $From).Hash -eq (Get-FileHash $To).Hash)) { Write-Host "app folder: $To already holds this build"; return $true }
    try { Copy-Item -Force $From $To -ErrorAction Stop; Write-Host "app folder: copied this build to $To"; $true }
    catch { Write-Host "PROBLEM  : could not copy the build to $To (is that app still running? stop it, then run again): $($_.Exception.Message)"; $false }
}

# True when the exe sits where installers put programs (Program Files, the per-user Programs folder).
function Test-InstalledPlace([string]$Exe) {
    $full = [IO.Path]::GetFullPath($Exe)
    $bases = @($env:ProgramFiles, ${env:ProgramFiles(x86)}, $env:ProgramW6432)
    if ($env:LOCALAPPDATA) { $bases += (Join-Path $env:LOCALAPPDATA 'Programs') }
    foreach ($b in $bases) {
        if ($b -and $full.StartsWith($b.TrimEnd([char]92) + [char]92, [StringComparison]::OrdinalIgnoreCase)) { return $true }
    }
    $false
}

function Test-Registered([string]$HubHome, [string]$Id) {
    $inv = Join-Path $HubHome 'inventory.json'
    if (-not (Test-Path $inv)) { return $false }
    $j = Get-Content -Raw $inv | ConvertFrom-Json
    if ($null -eq $j.modules) { return $false }
    [bool]($j.modules.PSObject.Properties.Name -contains $Id)
}

# Where the hub's record of an adopted module points: run[0] of <hub>\modules\<id>\<version>\module.toml (the copy
# the registry made). Returns $null when it cannot be read.
function Get-RegisteredExe([string]$HubHome, [string]$Id) {
    $inv = Join-Path $HubHome 'inventory.json'
    if (-not (Test-Path $inv)) { return $null }
    try {
        $j = Get-Content -Raw $inv | ConvertFrom-Json
        $rec = $j.modules.PSObject.Properties[$Id]
        if (-not $rec) { return $null }
        $mf = Join-Path $HubHome "modules\$Id\$($rec.Value.version)\module.toml"
        if (-not (Test-Path $mf)) { return $null }
        Get-RunExe (Get-Content -Raw -Encoding UTF8 $mf)
    } catch { $null }
}

# What scripts\foxglove_build_mark.py says about an exe (#1449): 0 a lab build, 3 not one, anything else:
# not answered.
function Get-LabAnswer([string]$Exe) {
    try { $null = & python -I (Join-Path $script:Root 'scripts\foxglove_build_mark.py') is-lab $Exe; $LASTEXITCODE }
    catch { -1 }
}

function Test-SamePath([string]$A, [string]$B) {
    if (-not $A -or -not $B) { return $false }
    $na = [IO.Path]::GetFullPath($A.Replace('/', '\')).TrimEnd('\')
    $nb = [IO.Path]::GetFullPath($B.Replace('/', '\')).TrimEnd('\')
    $na -ieq $nb
}

function Test-HubRunning([string]$PidFile) {
    if (-not (Test-Path $PidFile)) { return $false }
    $id = 0
    if (-not [int]::TryParse(((Get-Content $PidFile -Raw) + '').Trim(), [ref]$id)) { return $false }
    $p = Get-Process -Id $id -ErrorAction SilentlyContinue
    [bool]($p -and $p.ProcessName -eq 'hideout')
}

function Invoke-DemoUp {
    try { $demo = Get-DemoHome $DemoHome } catch { Write-Host "PROBLEM  : $($_.Exception.Message)"; return 1 }
    $hubHome = Join-Path $demo 'hub'
    $fgData = Join-Path $demo 'foxglove-data'
    $adoptDir = Join-Path $demo 'adopt'
    $pidFile = Join-Path $demo 'hub.pid'
    $fixedExe = Join-Path $demo 'apps\foxglove\foxglove.exe'   # the one path adopted for Foxglove, whatever the build's own path
    # The apps folder the hub reads next to its own exe: the files are only placed there.
    $sensorsDir = if ($HideoutExe) { Join-Path (Split-Path -Parent ([IO.Path]::GetFullPath($HideoutExe))) 'apps\sensors' } else { $null }
    $sensorsTmpl = Join-Path $script:Root 'crates\sensors\module.toml'
    $apply = $Adopt -or $Launch
    $problems = New-Object System.Collections.Generic.List[string]
    $mode = if ($Rollback) { 'ROLLBACK' } elseif ($Down) { 'DOWN' } elseif ($Launch) { 'LAUNCH' } elseif ($Adopt) { 'ADOPT only' } else { 'DRY RUN' }
    Write-Host "demo home: $demo   (mode: $mode)"

    if ($Down -or $Rollback) {
        if (Test-Path $pidFile) {
            $id = [int](Get-Content $pidFile -Raw)
            $p = Get-Process -Id $id -ErrorAction SilentlyContinue
            if ($p -and $p.ProcessName -eq 'hideout') { Write-Host "stopping demo hub pid $id"; Stop-Process -Id $id }
            else { Write-Host "demo hub pid $id is not running (or not a hideout process): nothing stopped" }
            Remove-Item $pidFile -ErrorAction SilentlyContinue
        } else { Write-Host 'no hub.pid: nothing stopped' }
        if ($Clean) { Write-Host "deleting $demo"; Remove-Item -Recurse -Force $demo -ErrorAction SilentlyContinue }
        if ($Clean -and $sensorsDir -and -not (Test-InstalledPlace $HideoutExe) -and (Test-Path $sensorsDir)) { Write-Host "deleting $sensorsDir"; Remove-Item -Recurse -Force $sensorsDir -ErrorAction SilentlyContinue }
        if ($Rollback) {
            if ($FoxgloveExe -and (Test-Path $FoxgloveExe)) {
                if ((Get-LabAnswer $FoxgloveExe) -eq 0) {
                    Write-Host "Not starting ${FoxgloveExe}: it is a lab build. Start your own Foxglove from the Start menu."
                    return 1
                }
                if ($Launch) { $p = Start-Hidden -File $FoxgloveExe; Write-Host "started standalone Foxglove pid $($p.Id) (no --module, no demo environment)" }
                else { Write-Host "dry run for the restart: with -Launch this starts: $FoxgloveExe (no arguments). The module-mode Foxglove ends by itself after the hub goes (30 s grace); do not start the standalone one while it still runs." }
            } else { Write-Host 'standalone Foxglove: pass -FoxgloveExe to start it, or start it as usual' }
        }
        return 0
    }

    # --- inputs ---
    $areteText = $null
    $aiId = 'thicket'   # the AI app's id, as its manifest gives it: thicket, or the old vulpes
    if (-not $AreteModuleDir) { $problems.Add("-AreteModuleDir is required (the folder with Thicket's module.toml)") }
    elseif (-not (Test-Path (Join-Path $AreteModuleDir 'module.toml'))) { $problems.Add("no module.toml in $AreteModuleDir") }
    else {
        $areteText = Get-Content -Raw -Encoding UTF8 (Join-Path $AreteModuleDir 'module.toml')
        if ($AreteExe) {
            if (-not (Test-Path $AreteExe)) { $problems.Add("-AreteExe not found: $AreteExe") } else { $areteText = Set-AreteRun $areteText $AreteExe }
        }
        $id = Get-ManifestId $areteText
        if ($id -cin 'thicket', 'vulpes') { $aiId = $id }
        else { $problems.Add("Thicket module.toml has id '$id': expected thicket (or the old vulpes)") }
        $run = Get-RunExe $areteText
        if (-not $run) { $problems.Add('Thicket module.toml has no run = [...]') }
        elseif ($run -match 'PLACEHOLDER') { $problems.Add("Thicket run[0] is still the placeholder ($run): pass -AreteExe <thicket.exe>") }
        elseif (-not (Test-Path $run)) { $problems.Add("Thicket run[0] does not exist: $run") }
        else { Write-Host ('{0,-9}: {1}  run[0] = {2}' -f $aiId, (Get-ManifestVersion $areteText), $run) }
    }
    $tmplPath = Join-Path $script:Root 'app\src\foxglove\hub_link\module.toml'
    $fgVer = $FoxgloveVersion
    if (-not $fgVer) {
        $m = [regex]::Match((Get-Content -Raw (Join-Path $script:Root 'app\Cargo.toml')), '(?m)^version\s*=\s*"([^"]+)"')
        if ($m.Success) { $fgVer = $m.Groups[1].Value }
    }
    if (-not $FoxgloveExe) { $problems.Add('-FoxgloveExe is required (a foxglove.exe of this build)') }
    elseif (-not (Test-Path $FoxgloveExe)) { $problems.Add("-FoxgloveExe not found: $FoxgloveExe") }
    elseif (-not (Test-Path $tmplPath)) { $problems.Add("Foxglove manifest template missing: $tmplPath") }
    else {
        $answer = Get-LabAnswer $FoxgloveExe
        if ($answer -eq 0) { $problems.Add("-FoxgloveExe is a lab build: $FoxgloveExe. A demo is not a lab run: pass a build made without --features lab-hooks.") }
        elseif ($answer -ne 3) { $problems.Add("could not check whether -FoxgloveExe is a lab build: $FoxgloveExe. Check that the file can be read and that python runs in this window, then run again.") }
        else { Write-Host "foxglove : $fgVer  build = $FoxgloveExe  run[0] = $fixedExe  (--module; the build is copied there)" }
    }
    if ($SensorsExe) {
        if (-not (Test-Path $SensorsExe)) { $problems.Add("-SensorsExe not found: $SensorsExe") }
        elseif (-not (Test-Path $sensorsTmpl)) { $problems.Add("PC sensors manifest missing: $sensorsTmpl") }
        elseif (-not $HideoutExe) { $problems.Add('-SensorsExe needs -HideoutExe: the app is placed next to it') }
        elseif (Test-InstalledPlace $HideoutExe) { $problems.Add("-SensorsExe is refused: $HideoutExe is an installed Hideout, and this script only places files next to a build. Use a hideout.exe from the repo's target folder.") }
        else { Write-Host "sensors  : build = $SensorsExe  place in $sensorsDir  (files only; the hub's Found card offers it)" }
    }
    if (-not $HideoutExe) { $problems.Add('-HideoutExe is required') }
    elseif (-not (Test-Path $HideoutExe)) { $problems.Add("-HideoutExe not found: $HideoutExe") }

    # --- plan ---
    $already = @{}
    foreach ($id in $aiId, 'foxglove') { $already[$id] = Test-Registered $hubHome $id }
    # An old-id manifest never adds a second AI app beside a registered thicket. (A thicket manifest over a
    # registered vulpes is adopted: the hub moves the record.)
    if ($aiId -eq 'vulpes' -and (Test-Registered $hubHome 'thicket')) { $already[$aiId] = $true }
    # Foxglove registered at another path than the fixed folder: the hub would keep (or fail on) the old path.
    $fgRegistered = if ($already['foxglove']) { Get-RegisteredExe $hubHome 'foxglove' } else { $null }
    $fgMoved = $already['foxglove'] -and -not (Test-SamePath $fgRegistered $fixedExe)
    $hubUp = Test-HubRunning $pidFile
    Write-Host "isolation: HIDEOUT_CONFIG_DIR=$hubHome  FOXGLOVE_CONFIG_DIR=$fgData (child processes only)"
    foreach ($id in $aiId, 'foxglove') {
        $what = if ($already[$id] -and -not ($id -eq 'foxglove' -and $fgMoved)) { 'already registered: skip' } else { 'register with hideout.exe --adopt' }
        Write-Host ('plan     : {0,-9} {1}' -f $id, $what)
    }
    if ($SensorsExe) { Write-Host ('plan     : {0,-9} place sensors.exe + module.toml in {1} (no adopt)' -f 'sensors', $sensorsDir) }
    if ($fgMoved) {
        $was = if ($fgRegistered) { $fgRegistered } else { '(unreadable)' }
        Write-Host "WARNING  : foxglove is registered at $was, not the fixed folder $fixedExe; the hub would run (or miss) that old path."
        if ($hubUp) {
            $problems.Add("foxglove path differs and the demo hub is running, so it is not re-adopted. Manual step: demo-up.ps1 -DemoHome '$demo' -Down, then run again with -Adopt (the Keep-my-OK for the old path is voided once; grants stay)")
        } else { Write-Host 'plan     : foxglove re-adopt at the fixed folder (hideout.exe --adopt again; grants stay, the exe binding is re-asked once)' }
    }
    $hub = if ($Launch) { 'YES (-Launch)' } else { 'no (needs -Launch)' }
    Write-Host "plan     : hub start $hub; nothing else is started by this script"
    foreach ($p in $problems) { Write-Host "PROBLEM  : $p" }
    if (-not $apply) { Write-Host 'dry run: nothing written, nothing started. Add -Adopt or -Launch.'; return [int]($problems.Count -gt 0) }
    if ($problems.Count) { return 1 }

    # --- apply ---
    New-Item -ItemType Directory -Force $hubHome, $fgData, $adoptDir | Out-Null
    # One fixed app folder: copy this build there (skipped when identical or already that file).
    if (-not (Copy-Build $FoxgloveExe $fixedExe)) { return 1 }
    if ($SensorsExe) {
        if (-not (Copy-Build $SensorsExe (Join-Path $sensorsDir 'sensors.exe'))) { return 1 }
        if (-not (Copy-Build $sensorsTmpl (Join-Path $sensorsDir 'module.toml'))) { return 1 }
        Write-Host 'next     : in the hub, Found on this PC: Add PC sensors, then Allow what it asks for'
    }
    $env:HIDEOUT_CONFIG_DIR = $hubHome; $env:FOXGLOVE_CONFIG_DIR = $fgData
    $windowsBefore = $env:FOXGLOVE_LAB_REAL_WINDOWS
    try {
        $utf8 = New-Object Text.UTF8Encoding $false
        if (-not $already[$aiId]) {
            $d = Join-Path $adoptDir $aiId; New-Item -ItemType Directory -Force $d | Out-Null
            [IO.File]::WriteAllText((Join-Path $d 'module.toml'), $areteText, $utf8)
            $r = & $HideoutExe --adopt $d 2>&1; Write-Host "adopt ${aiId}: $r"; if ($LASTEXITCODE) { return 1 }
        }
        if (-not $already['foxglove'] -or $fgMoved) {
            $d = Join-Path $adoptDir 'foxglove'; New-Item -ItemType Directory -Force $d | Out-Null
            $fgText = New-FoxgloveManifest (Get-Content -Raw -Encoding UTF8 $tmplPath) $fgVer $fixedExe
            [IO.File]::WriteAllText((Join-Path $d 'module.toml'), $fgText, $utf8)
            $r = & $HideoutExe --adopt $d 2>&1; Write-Host "adopt foxglove: $r"; if ($LASTEXITCODE) { return 1 }
        }
        if ($aiId -eq 'vulpes' -and -not (Test-Registered $hubHome 'vulpes') -and (Test-Registered $hubHome 'thicket')) { $aiId = 'thicket' }
        foreach ($id in $aiId, 'foxglove') { Write-Host ('check    : inventory has {0}: {1}' -f $id, (Test-Registered $hubHome $id)) }
        if ($Launch) {
            # The demo is there to be looked at: its Foxglove may put windows on the desktop (#1528).
            $env:FOXGLOVE_LAB_REAL_WINDOWS = '1'
            $p = Start-Hidden -File $HideoutExe
            Set-Content -Path $pidFile -Value $p.Id
            Write-Host "started demo hub pid $($p.Id) (pid file $pidFile). Undo: demo-up.ps1 -Down -Clean -DemoHome '$demo'"
            Write-Host "check    : log $hubHome\logs\hideout.log; the hub window is the demo (docs/hideout-demo.md)"
        }
    } finally {
        Remove-Item Env:HIDEOUT_CONFIG_DIR, Env:FOXGLOVE_CONFIG_DIR -ErrorAction SilentlyContinue
        $env:FOXGLOVE_LAB_REAL_WINDOWS = $windowsBefore   # $null takes it out again
    }
    0
}

if ($MyInvocation.InvocationName -ne '.') { exit (Invoke-DemoUp) }
