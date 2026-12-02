# MIT. Roll back or remove the script-deployed Hideout (the other half of deploy-hideout.ps1). Per user only.
#
#   powershell -File scripts\ops\rollback-hideout.ps1 [-WhatIf]            # back to the newest kept previous version
#   powershell -File scripts\ops\rollback-hideout.ps1 -To <folder name>      # a named folder under <Root>\previous
#   powershell -File scripts\ops\rollback-hideout.ps1 -Remove [-WhatIf]      # take Hideout off the PC
#
# Rollback: the current exe goes to <Root>\previous\<stamp>-<version>-rolled-back\ (kept), the chosen previous exe
# is copied back (its folder stays) and the Installer record's Version follows it.
# -Remove: deletes hideout.exe, LICENSE-hideout, the Start menu shortcut and the Installer values, but only what the
# record says is this folder's. A Startup Hideout.lnk that starts this exe is first removed the way the MSI does
# (hideout.exe --autostart-remove, hidden, 20 s limit). It KEEPS <Root>\previous, %LOCALAPPDATA%\Hideout and
# %APPDATA%\Hideout (the user's data and config) and never touches Foxglove or HKLM.
# -Root / -RegistryRoot / -StartMenuDir / -StartupDir override the real places (tests, lab).
param(
    [switch]$Remove,
    [string]$To,
    [string]$Root,
    [string]$RegistryRoot,
    [string]$StartMenuDir,
    [string]$StartupDir,
    [Alias('DryRun')][switch]$WhatIf
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'deploy-hideout-common.ps1')
$paths = Resolve-DeployPaths -Root $Root -RegistryRoot $RegistryRoot -StartMenuDir $StartMenuDir -StartupDir $StartupDir
function Say([string]$m) { Write-Host $m }
function Fail([string]$m) { Write-Host "REFUSED: $m"; exit 1 }
$was = Get-InstallerRecord $paths.InstallerKey
$haveExe = Test-Path -LiteralPath $paths.Exe -PathType Leaf
Say $(if ($WhatIf) { 'DRY RUN (-WhatIf: nothing is changed)' } else { 'APPLY' })
Say "install folder: $($paths.Root)"
Say "record key    : $($paths.InstallerKey)"

if ($Remove) {
    $ours = $was -and $was['Exe'] -eq $paths.Exe
    if (-not $haveExe -and -not $ours) { Say 'nothing to remove: no exe here and no record for it.'; exit 0 }
    $autostart = (Get-LnkTarget $paths.StartupLnk) -eq $paths.Exe
    if ($autostart) { Say 'plan: autostart  Start with Windows is on for this exe: run hideout.exe --autostart-remove first (hidden)' }
    if ($haveExe) { Say "plan: files      delete $($paths.Exe) and LICENSE-hideout" }
    if ((Get-LnkTarget $paths.StartMenuLnk) -eq $paths.Exe) { Say "plan: shortcut   delete $($paths.StartMenuLnk)" }
    if ($ours) { Say 'plan: record     delete the Installer key values (App, Exe, Version, Shortcut)' } elseif ($was) { Say 'plan: record     the record names another exe: left as it is' }
    Say "kept        : $($paths.Previous) (previous versions), %LOCALAPPDATA%\Hideout, %APPDATA%\Hideout, Foxglove."
    if ($WhatIf) { Say 'dry run done.'; exit 0 }
    if ($autostart -and $haveExe) {
        $r = Invoke-Bounded -File $paths.Exe -Arguments @('--autostart-remove') -TimeoutSec 20
        if ($r.Code -ne 0) { Fail "hideout.exe --autostart-remove did not finish (exit $($r.Code)); nothing was removed. Turn Start with Windows off in Hideout, then run again." }
    }
    # the record first: nothing then trusts an exe that is going away
    if ($ours) {
        Remove-ItemProperty -LiteralPath $paths.InstallerKey -Name 'App', 'Exe', 'Version', 'Shortcut' -ErrorAction SilentlyContinue
        $left = Get-Item -LiteralPath $paths.InstallerKey -ErrorAction SilentlyContinue
        if ($left -and $left.ValueCount -eq 0 -and $left.SubKeyCount -eq 0) { Remove-Item -LiteralPath $paths.InstallerKey -Force }
    }
    if ((Get-LnkTarget $paths.StartMenuLnk) -eq $paths.Exe) { Remove-Item -LiteralPath $paths.StartMenuLnk -Force }
    if ($haveExe) { Remove-Item -LiteralPath $paths.Exe -Force }
    Remove-Item -LiteralPath (Join-Path $paths.Root 'LICENSE-hideout') -Force -ErrorAction SilentlyContinue
    Say 'removed Hideout (previous versions and the user''s data kept).'
    exit 0
}

if (-not (Test-Path -LiteralPath $paths.Previous -PathType Container)) { Fail "no previous version kept under $($paths.Previous): nothing to roll back to. Use -Remove to take Hideout off." }
$cands = @(Get-ChildItem -LiteralPath $paths.Previous -Directory | Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'hideout.exe') -PathType Leaf } | Sort-Object CreationTimeUtc, Name)
# the newest kept version; a '-rolled-back' folder (what a rollback replaced) is chosen only by name with -To
if ($To) { $pick = $cands | Where-Object { $_.Name -eq $To } | Select-Object -First 1 } else { $pick = $cands | Where-Object { $_.Name -notmatch 'rolled-back' } | Select-Object -Last 1 }
if (-not $pick) { Fail $(if ($To) { "no kept version named '$To'. Kept: $(($cands | ForEach-Object Name) -join ', ')" } else { 'no kept version has a hideout.exe' }) }
$prevRec = $null
$recFile = Join-Path $pick.FullName 'record.json'
if (Test-Path -LiteralPath $recFile) { $prevRec = Get-Content -Raw -LiteralPath $recFile | ConvertFrom-Json }
$ver = if ($prevRec -and $prevRec.Version) { [string]$prevRec.Version } else { $null }
Say "roll back to: $($pick.FullName) (version $(if ($ver) { $ver } else { 'unknown' }))"
Say "plan: files   move the current exe to $($paths.Previous)\<stamp>-<version>-rolled-back\ (kept), copy the kept exe back"
Say "plan: record  Version=$(if ($ver) { $ver } else { 'unchanged' }), App and Exe as for this folder"
if ($WhatIf) { Say 'dry run done.'; exit 0 }

$new = $paths.Exe + '.new'
Copy-Item -LiteralPath (Join-Path $pick.FullName 'hideout.exe') -Destination $new -Force
$kept = $null
try {
    if ($haveExe) { $kept = Save-Previous $paths $was '-rolled-back' }
    Move-Item -LiteralPath $new -Destination $paths.Exe
} catch {
    if ($kept -and -not (Test-Path -LiteralPath $paths.Exe)) { Move-Item -LiteralPath (Join-Path $kept 'hideout.exe') -Destination $paths.Exe }
    Remove-Item -LiteralPath $new -Force -ErrorAction SilentlyContinue
    throw
}
$newVer = if ($ver) { $ver } elseif ($was) { $was['Version'] } else { $null }
$rec = [ordered]@{ App = $paths.Root + '\'; Exe = $paths.Exe; Version = $newVer; Shortcut = $(if ($was -and $null -ne $was['Shortcut']) { $was['Shortcut'] } else { 1 }) }
Set-InstallerRecord $paths.InstallerKey $rec
Say "rolled back to $($pick.Name); the exe it replaced is kept in $kept"
exit 0
