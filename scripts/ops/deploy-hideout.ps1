# MIT. Put Hideout on this PC without the MSI (gap 1 of review/hideout-gap-list.md). Per user only.
#
#   powershell -File scripts\ops\deploy-hideout.ps1 -Exe <built hideout.exe> [-Version 0.1.0] [-WhatIf]
#   powershell -File scripts\ops\deploy-hideout.ps1 -Build        # builds first (build slot, no console window)
#   ... -AppExe workbench=<built hideout-workbench.exe>              # an app that ships beside Hideout (A3 S6)
#
# What it does, in this order:
#   1. refuses an exe that is not the build without lab switches (scripts\hideout_build_mark.py reads the file;
#      nothing is run);
#   2. copies hideout.exe + LICENSE-hideout to -Root (default %LOCALAPPDATA%\Programs\Hideout). A different exe
#      already there is MOVED to <Root>\previous\<stamp>-<version>\ (with the old record), never deleted;
#   3. writes HKCU\Software\Hideout\Installer: App, Exe, Version, Shortcut (what the MSI writes; hand-over and
#      Start with Windows trust only this exe);
#   4. makes the Start menu shortcut "Hideout".
#   Apps beside Hideout (shipped-apps.json; today the Workbench): with -AppExe <folder>=<exe>, or -Build, which builds
#   them too, each goes to <Root>\apps\<folder>\ as exactly two files: its program (refused unless the file carries
#   the app's mark, so a test program is never shipped) and the repo's module.toml. The hub's Found card offers it
#   (contract, "Apps next to Hideout"); nothing is registered or started here. A changed app's old files go to the
#   same previous\<stamp>-<version>\ folder (hideout.exe is then copied there, not moved, when it is unchanged).
# It registers nothing at sign-in (no Startup entry, no Run value), touches no HKLM, service or system setting,
# never starts hideout.exe, and never touches %LOCALAPPDATA%\Hideout or %APPDATA%\Hideout (the user's data).
# Re-running with the same exe changes nothing. Undo: scripts\ops\rollback-hideout.ps1.
#
# -WhatIf (alias -DryRun) prints the plan and changes nothing.
# -Root, -RegistryRoot, -StartMenuDir override the real places: tests and the lab use a temp folder and a scratch
# HKCU subkey. A real run is an On-call step on the user's PC (the user's go first); agents and tests never do it.
param(
    [string]$Exe,
    [string]$Version,
    [switch]$Build,
    [string[]]$AppExe = @(),            # <folder>=<exe>, several joined by ';' through -File
    [string]$Root,
    [string]$RegistryRoot,
    [string]$StartMenuDir,
    [Alias('DryRun')][switch]$WhatIf
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'deploy-hideout-common.ps1')
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$paths = Resolve-DeployPaths -Root $Root -RegistryRoot $RegistryRoot -StartMenuDir $StartMenuDir
function Say([string]$m) { Write-Host $m }
function Fail([string]$m) { Write-Host "REFUSED: $m"; exit 1 }

if (-not (Enter-SwapLock $paths.Root)) { Fail 'another deploy or rollback is running for this install folder; wait for it to finish' }
try {   # the lock is given back on every way out (finally), also when the script ran with & in a long-lived shell
# A swap that was killed or failed halfway left <Root>\swap.json: put the previous set back first (not under -WhatIf).
try { $null = Invoke-StartupRecovery $paths -WhatIf:$WhatIf } catch { Fail "an interrupted swap could not be undone: $($_.Exception.Message)" }

if (-not $Version) {
    $m = Select-String -LiteralPath (Join-Path $repo 'crates\hideout\Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $m) { Fail 'no -Version and none in crates\hideout\Cargo.toml' }
    $Version = $m.Matches[0].Groups[1].Value
}
if ($Version -notmatch '^\d{1,3}\.\d{1,3}\.\d{1,5}$') { Fail "-Version must be MAJOR.MINOR.PATCH (the MSI's rule), got '$Version'" }

$shipped = @(Get-ShippedApps)
$appFrom = [ordered]@{}
foreach ($pair in @($AppExe | ForEach-Object { $_ -split ';' } | Where-Object { $_.Trim() })) {
    $k, $v = $pair -split '=', 2
    $k = $k.Trim()
    if (-not ($shipped | Where-Object { $_.Folder -eq $k })) { Fail "-AppExe names '$k', which is not an app that ships beside Hideout ($(($shipped | ForEach-Object Folder) -join ', '))" }
    if (-not $v) { Fail "-AppExe $k needs =<path of its exe>" }
    $appFrom[$k] = $v.Trim()
}

$toBuild = @()   # apps -Build makes in this run: under -WhatIf, the file there now is an older build, not judged
if ($Build) {
    if ($WhatIf) { Say 'plan: build  cargo build --release --locked -p hideout --no-default-features  (through scripts\build-slot.ps1)' }
    else {
        $env:FOXGLOVE_NO_CLEAN = '1'
        $r = Invoke-Bounded -File (Get-Command powershell).Source -TimeoutSec 3000 -WorkDir $repo -Arguments @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $repo 'scripts\build-slot.ps1'),
            'cargo', 'build', '--release', '--locked', '-p', 'hideout', '--no-default-features')
        if ($r.Code -ne 0) { Fail "cargo build failed (exit $($r.Code)): $($r.Err)" }
    }
    if (-not $Exe) {
        $td = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }
        $Exe = Join-Path $td 'release\hideout.exe'
    }
    # The apps beside Hideout, each from its own workspace, one build at a time through the same slot.
    foreach ($app in $shipped | Where-Object { -not $appFrom.Contains($_.Folder) }) {
        $ws = Join-Path $repo $app.Workspace
        $argv = @('cargo', 'build', '--release', '--locked', '--manifest-path', $ws, '-p', $app.Crate)
        if ($WhatIf) { Say "plan: build  $($argv -join ' ')  (through scripts\build-slot.ps1)" }
        else {
            $r = Invoke-Bounded -File (Get-Command powershell).Source -TimeoutSec 3000 -WorkDir $repo -Arguments (@(
                '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $repo 'scripts\build-slot.ps1')) + $argv)
            if ($r.Code -ne 0) { Fail "cargo build of $($app.Crate) failed (exit $($r.Code)): $($r.Err)" }
        }
        $td = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path (Split-Path -Parent $ws) 'target' }
        $appFrom[$app.Folder] = Join-Path $td "release\$($app.Program)"
        $toBuild += $app.Folder
    }
}
if (-not $Exe) { Fail 'give -Exe <built hideout.exe> (or -Build)' }
if ($Exe -notmatch '^[A-Za-z]:[\\/]') { Fail "-Exe must be an absolute local path: $Exe" }
$src = [IO.Path]::GetFullPath($Exe)
$haveSrc = Test-Path -LiteralPath $src -PathType Leaf
if (-not $haveSrc) { if ($Build -and $WhatIf) { Say "note: $src does not exist yet (the build would make it)" } else { Fail "-Exe not found: $src" } }
$licence = Join-Path $repo 'crates\hideout\wix\LICENSE-hideout'
if (-not (Test-Path -LiteralPath $licence)) { Fail "LICENSE-hideout missing at $licence" }

if ($haveSrc) {
    $m = Invoke-Bounded -File 'python' -Arguments @('-I', (Join-Path $repo 'scripts\hideout_build_mark.py'), $src) -TimeoutSec 60
    if ($m.Code -ne 0) { Fail "not the build without lab switches: $($m.Out.Trim()) $($m.Err.Trim())" }
}

# Each app to place: refused unless it is the named program and carries its mark; module.toml comes from the repo.
$apps = @()
foreach ($app in $shipped | Where-Object { $appFrom.Contains($_.Folder) }) {
    $from = $appFrom[$app.Folder]
    if ($from -notmatch '^[A-Za-z]:[\\/]') { Fail "-AppExe $($app.Folder) must be an absolute local path: $from" }
    $from = [IO.Path]::GetFullPath($from)
    $haveApp = (Test-Path -LiteralPath $from -PathType Leaf) -and -not ($WhatIf -and $toBuild -contains $app.Folder)
    if (-not $haveApp -and -not ($Build -and $WhatIf)) { Fail "$($app.Folder): $from not found" }
    if ((Split-Path -Leaf $from) -ne $app.Program) { Fail "$($app.Folder): the program must be named $($app.Program), got $(Split-Path -Leaf $from)" }
    if ($haveApp -and -not (Test-AppMark $from $app.Mark)) { Fail "$($app.Folder): $from is not a Windows program carrying '$($app.Mark)' (a test program, a debug build or another file); nothing ships" }
    if (-not (Test-Path -LiteralPath $app.Manifest -PathType Leaf)) { Fail "$($app.Folder): its module.toml is missing at $($app.Manifest)" }
    $at = Get-AppPlace $paths $app
    $same = $haveApp -and (Test-SameFile $from $at.Program) -and (Test-SameFile $app.Manifest $at.Manifest)
    $extra = @(if (Test-Path -LiteralPath $at.Dir) { Get-ChildItem -LiteralPath $at.Dir -Force | Where-Object { $_.Name -notin $app.Program, 'module.toml' } | ForEach-Object Name })
    $apps += [pscustomobject]@{ App = $app; From = $from; At = $at; Same = $same; Old = (Test-Path -LiteralPath $at.Program); Extra = $extra }
}
$appsChange = @($apps | Where-Object { -not $_.Same })

$was = Get-InstallerRecord $paths.InstallerKey
$haveExe = Test-Path -LiteralPath $paths.Exe -PathType Leaf
$same = $haveExe -and $haveSrc -and (Test-SameFile $src $paths.Exe)
$record = [ordered]@{ App = $paths.Root + '\'; Exe = $paths.Exe; Version = $Version; Shortcut = 1 }
$recordOk = $was -and $was['App'] -eq $record.App -and $was['Exe'] -eq $record.Exe -and $was['Version'] -eq $Version -and $was['Shortcut'] -eq 1
$lnkOk = (Get-LnkTarget $paths.StartMenuLnk) -eq $paths.Exe

Say $(if ($WhatIf) { 'DRY RUN (-WhatIf: nothing is changed)' } else { 'DEPLOY' })
Say "exe from      : $src"
Say "install folder: $($paths.Root)"
Say "record key    : $($paths.InstallerKey)"
Say "start menu    : $($paths.StartMenuLnk)"
if ($same) { Say 'plan: files    same hideout.exe already in place, no file change' }
else {
    if ($haveExe) { Say "plan: files    move the current exe to $($paths.Previous)\<stamp>-<version>\ (kept, with its record)" }
    Say "plan: files    copy hideout.exe and LICENSE-hideout into $($paths.Root)"
}
foreach ($a in $apps) {
    if ($a.Same) { Say "plan: app      $($a.App.Folder): the same $($a.App.Program) and module.toml already in $($a.At.Dir), no change" }
    else {
        if ($a.Old) { Say "plan: app      $($a.App.Folder): move its current files to $($paths.Previous)\<stamp>-<version>\apps\$($a.App.Folder)\ (kept)" }
        Say "plan: app      $($a.App.Folder): copy $($a.App.Program) and module.toml into $($a.At.Dir) (the hub's Found card offers it; nothing is registered or started)"
    }
    if ($a.Extra.Count) { Say "note: app      $($a.App.Folder): other files in $($a.At.Dir) are left as they are: $($a.Extra -join ', ')" }
}
if ($recordOk) { Say 'plan: record   already App/Exe/Version/Shortcut as below, no change' } else { Say "plan: record   App=$($record.App) Exe=$($record.Exe) Version=$Version Shortcut=1" }
if ($lnkOk) { Say 'plan: shortcut already points at the exe, no change' } else { Say 'plan: shortcut make the Start menu shortcut "Hideout"' }
Say 'not done: no Startup entry or Run value (Start with Windows stays off), no process started, no HKLM, no user data touched.'
if ($WhatIf) { Say 'dry run done. Run again without -WhatIf to do the steps above (On-call, after the user''s go).'; exit 0 }
if ($same -and $recordOk -and $lnkOk -and -not $appsChange.Count) { Say 'already deployed: nothing to change.'; exit 0 }

$null = New-Item -ItemType Directory -Path $paths.Root -Force
$kept = $null
$movedApps = @($appsChange | Where-Object { $_.Old } | ForEach-Object { $_.App.Folder })
$placed = @()   # what this swap puts in place, with its hash: Restore-Swap replaces only those
if (-not $same) { $placed += @{ path = $paths.Exe; sha256 = (Get-Sha $src) } }
foreach ($a in $appsChange) {
    $placed += @{ path = $a.At.Program; sha256 = (Get-Sha $a.From) }, @{ path = $a.At.Manifest; sha256 = (Get-Sha $a.App.Manifest) }
}
$installing = @($appsChange | ForEach-Object { $_.App.Folder })
try {
    if (-not $same) {
        $new = $paths.Exe + '.new'
        Copy-Item -LiteralPath $src -Destination $new -Force
        if (-not (Test-SameFile $src $new)) { Remove-Item -LiteralPath $new -Force; throw 'the copy does not match the source; nothing was changed' }
        if ($haveExe) { $kept = Save-Previous $paths $was '' -Apps $movedApps -Op deploy -Placed $placed -Installing $installing }
        Move-Item -LiteralPath $new -Destination $paths.Exe
        Copy-Item -LiteralPath $licence -Destination (Join-Path $paths.Root 'LICENSE-hideout') -Force
    } elseif ($movedApps.Count -and $haveExe) {
        # Only an app changed: its old files are kept beside a copy of the unchanged exe, so a rollback has both.
        $kept = Save-Previous $paths $was '' -CopyExe -Apps $movedApps -Op deploy -Placed $placed -Installing $installing
    }
    foreach ($a in $appsChange) {
        # A program left over (no exe to keep it beside, on a first deploy) is moved aside next to itself, never deleted.
        if (Test-Path -LiteralPath $a.At.Program) { Move-Item -LiteralPath $a.At.Program -Destination ($a.At.Program + '.old-' + (New-Stamp)) }
        Install-File $a.From $a.At.Program
        Invoke-Fault 'deploy-after-app-program'
        Install-File $a.App.Manifest $a.At.Manifest
        Say "app placed   : $($a.App.Folder) in $($a.At.Dir)"
    }
    # the record goes last: hand-over trusts the recorded exe, which now exists
    Set-InstallerRecord $paths.InstallerKey $record
    if (-not $lnkOk) { New-StartMenuShortcut $paths.StartMenuLnk $paths.Exe $paths.Root }
} catch {
    # any step after the first live move: put the hub, the apps, their manifests and the record back as one set
    Undo-FailedSwap $paths $_
    Remove-Item -LiteralPath ($paths.Exe + '.new') -Force -ErrorAction SilentlyContinue
    throw
}
Complete-Swap $paths
if ($kept) { Say "kept previous : $kept" }
Say "deployed Hideout $Version to $($paths.Root). Rollback: scripts\ops\rollback-hideout.ps1."
exit 0
} finally { Exit-SwapLock }
