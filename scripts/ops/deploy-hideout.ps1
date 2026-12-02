# MIT. Put Hideout on this PC without the MSI (gap 1 of review/hideout-gap-list.md). Per user only.
#
#   powershell -File scripts\ops\deploy-hideout.ps1 -Exe <built hideout.exe> [-Version 0.1.0] [-WhatIf]
#   powershell -File scripts\ops\deploy-hideout.ps1 -Build        # builds first (build slot, no console window)
#
# What it does, in this order:
#   1. refuses an exe that is not the build without lab switches (scripts\hideout_build_mark.py reads the file;
#      nothing is run);
#   2. copies hideout.exe + LICENSE-hideout to -Root (default %LOCALAPPDATA%\Programs\Hideout). A different exe
#      already there is MOVED to <Root>\previous\<stamp>-<version>\ (with the old record), never deleted;
#   3. writes HKCU\Software\Hideout\Installer: App, Exe, Version, Shortcut (what the MSI writes; hand-over and
#      Start with Windows trust only this exe);
#   4. makes the Start menu shortcut "Hideout".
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

if (-not $Version) {
    $m = Select-String -LiteralPath (Join-Path $repo 'crates\hideout\Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $m) { Fail 'no -Version and none in crates\hideout\Cargo.toml' }
    $Version = $m.Matches[0].Groups[1].Value
}
if ($Version -notmatch '^\d{1,3}\.\d{1,3}\.\d{1,5}$') { Fail "-Version must be MAJOR.MINOR.PATCH (the MSI's rule), got '$Version'" }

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
if ($recordOk) { Say 'plan: record   already App/Exe/Version/Shortcut as below, no change' } else { Say "plan: record   App=$($record.App) Exe=$($record.Exe) Version=$Version Shortcut=1" }
if ($lnkOk) { Say 'plan: shortcut already points at the exe, no change' } else { Say 'plan: shortcut make the Start menu shortcut "Hideout"' }
Say 'not done: no Startup entry or Run value (Start with Windows stays off), no process started, no HKLM, no user data touched.'
if ($WhatIf) { Say 'dry run done. Run again without -WhatIf to do the steps above (On-call, after the user''s go).'; exit 0 }
if ($same -and $recordOk -and $lnkOk) { Say 'already deployed: nothing to change.'; exit 0 }

$null = New-Item -ItemType Directory -Path $paths.Root -Force
$kept = $null
if (-not $same) {
    $new = $paths.Exe + '.new'
    Copy-Item -LiteralPath $src -Destination $new -Force
    if (-not (Test-SameFile $src $new)) { Remove-Item -LiteralPath $new -Force; throw 'the copy does not match the source; nothing was changed' }
    try {
        if ($haveExe) { $kept = Save-Previous $paths $was '' }
        Move-Item -LiteralPath $new -Destination $paths.Exe
    } catch {
        # put the previous exe back so the recorded exe still exists
        if ($kept -and -not (Test-Path -LiteralPath $paths.Exe)) { Move-Item -LiteralPath (Join-Path $kept 'hideout.exe') -Destination $paths.Exe }
        Remove-Item -LiteralPath $new -Force -ErrorAction SilentlyContinue
        throw
    }
    Copy-Item -LiteralPath $licence -Destination (Join-Path $paths.Root 'LICENSE-hideout') -Force
}
# the record goes last: hand-over trusts the recorded exe, which now exists
Set-InstallerRecord $paths.InstallerKey $record
if (-not $lnkOk) { New-StartMenuShortcut $paths.StartMenuLnk $paths.Exe $paths.Root }
if ($kept) { Say "kept previous : $kept" }
Say "deployed Hideout $Version to $($paths.Root). Rollback: scripts\ops\rollback-hideout.ps1."
exit 0
