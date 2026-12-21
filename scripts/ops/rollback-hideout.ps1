# MIT. Roll back or remove the script-deployed Hideout (the other half of deploy-hideout.ps1). Per user only.
#
#   powershell -File scripts\ops\rollback-hideout.ps1 [-WhatIf]            # back to the newest kept previous version
#   powershell -File scripts\ops\rollback-hideout.ps1 -To <folder name>      # a named folder under <Root>\previous
#   powershell -File scripts\ops\rollback-hideout.ps1 -Remove [-WhatIf]      # take Hideout off the PC
#
# Rollback: the current exe goes to <Root>\previous\<stamp>-<version>-rolled-back\ (kept), the chosen previous exe
# is copied back (its folder stays) and the Installer record's Version follows it. The apps beside Hideout
# (shipped-apps.json, <Root>\apps\<folder>\) follow the same way: the current ones go into the kept folder, and
# the chosen folder's own are copied back; an app the chosen version didn't have is taken off with it.
# -Remove: deletes hideout.exe, LICENSE-hideout, the apps' named files beside it, the Start menu shortcut and the
# Installer values, but only what the record says is this folder's. A Startup Hideout.lnk that starts this exe is first removed the way the MSI does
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
if (-not (Enter-SwapLock $paths.Root)) { Fail 'another deploy or rollback is running for this install folder; wait for it to finish' }
try {   # the lock is given back on every way out (finally), also when the script ran with & in a long-lived shell
# A swap that was killed or failed halfway left <Root>\swap.json: put the previous set back first (not under -WhatIf).
try { $recovered = Invoke-StartupRecovery $paths -WhatIf:$WhatIf } catch { Fail "an interrupted swap could not be undone: $($_.Exception.Message)" }
if ($recovered -eq 'restored' -and -not $To -and -not $Remove) {
    # the recovery already put the previous version back: going on would roll back one version too far
    $r = Get-InstallerRecord $paths.InstallerKey
    Say "recovered to $(if ($r -and $r['Version']) { $r['Version'] } else { 'the version that was installed' }); run rollback again to go further back."
    exit 0
}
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
    foreach ($app in Get-ShippedApps) {
        $at = Get-AppPlace $paths $app
        if ((Test-Path -LiteralPath $at.Program) -or (Test-Path -LiteralPath $at.Manifest)) { Say "plan: app        delete $($app.Program) and module.toml in $($at.Dir)" }
    }
    if ((Get-LnkTarget $paths.StartMenuLnk) -eq $paths.Exe) { Say "plan: shortcut   delete $($paths.StartMenuLnk)" }
    if ($ours) { Say 'plan: record     delete the Installer key values (App, Exe, Version, Shortcut)' } elseif ($was) { Say 'plan: record     the record names another exe: left as it is' }
    Say "kept        : $($paths.Previous) (previous versions), %LOCALAPPDATA%\Hideout, %APPDATA%\Hideout, Foxglove."
    # A running app program can't be deleted: refuse before anything changes.
    foreach ($app in Get-ShippedApps) {
        $at = Get-AppPlace $paths $app
        $name = [IO.Path]::GetFileNameWithoutExtension($app.Program)
        $running = @(Get-Process -Name $name -ErrorAction SilentlyContinue | Where-Object { try { $_.Path -ieq $at.Program } catch { $false } })
        if ($running.Count) { Fail "$($app.Program) runs from $($at.Dir) (pid $(($running | ForEach-Object Id) -join ', ')): quit the app in Hideout (or quit Hideout), then run -Remove again. Nothing was removed." }
    }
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
    $left = @()
    foreach ($app in Get-ShippedApps) {
        # Only the two named files; another file there (the user's) keeps the folder.
        $at = Get-AppPlace $paths $app
        Remove-Item -LiteralPath $at.Program, $at.Manifest -Force -ErrorAction SilentlyContinue
        $left += @($at.Program, $at.Manifest | Where-Object { Test-Path -LiteralPath $_ })
        foreach ($d in $at.Dir, (Split-Path -Parent $at.Dir)) {
            if ((Test-Path -LiteralPath $d) -and -not @(Get-ChildItem -LiteralPath $d -Force).Count) { Remove-Item -LiteralPath $d -Force }
        }
    }
    if ($left.Count) {
        Say "NOT REMOVED: $($left -join ', ') (in use?). Quit the app in Hideout, then run -Remove again; the rest is off."
        exit 1
    }
    Say 'removed Hideout (previous versions and the user''s data kept).'
    exit 0
}

if (-not (Test-Path -LiteralPath $paths.Previous -PathType Container)) { Fail "no previous version kept under $($paths.Previous): nothing to roll back to. Use -Remove to take Hideout off." }
$cands = @(Get-ChildItem -LiteralPath $paths.Previous -Directory | Where-Object { Test-KeptComplete $_.FullName } | Sort-Object CreationTimeUtc, Name)
# the newest kept version; a '-rolled-back' folder (what a rollback replaced) is chosen only by name with -To
if ($To) { $pick = $cands | Where-Object { $_.Name -eq $To } | Select-Object -First 1 } else { $pick = $cands | Where-Object { $_.Name -notmatch 'rolled-back' } | Select-Object -Last 1 }
if (-not $pick) { Fail $(if ($To) { "no kept version named '$To'. Kept: $(($cands | ForEach-Object Name) -join ', ')" } else { 'no complete kept version (a folder needs hideout.exe and its complete.marker/record.json)' }) }
$prevRec = $null
$recFile = Join-Path $pick.FullName 'record.json'
if (Test-Path -LiteralPath $recFile) { $prevRec = Get-Content -Raw -LiteralPath $recFile | ConvertFrom-Json }
$ver = if ($prevRec -and $prevRec.Version) { [string]$prevRec.Version } else { $null }
Say "roll back to: $($pick.FullName) (version $(if ($ver) { $ver } else { 'unknown' }))"
Say "plan: files   move the current exe to $($paths.Previous)\<stamp>-<version>-rolled-back\ (kept), copy the kept exe back"
foreach ($app in Get-ShippedApps) {
    if (Test-Path -LiteralPath (Join-Path $pick.FullName "apps\$($app.Folder)\$($app.Program)")) { Say "plan: app     $($app.Folder): the kept $($app.Program) and module.toml go back beside it" }
    elseif (Test-Path -LiteralPath (Get-AppPlace $paths $app).Program) { Say "plan: app     $($app.Folder): that version had none beside it, so the current one is kept in the rolled-back folder and taken off" }
}
Say "plan: record  Version=$(if ($ver) { $ver } else { 'unchanged' }), App and Exe as for this folder"
if ($WhatIf) { Say 'dry run done.'; exit 0 }

$new = $paths.Exe + '.new'
Copy-Item -LiteralPath (Join-Path $pick.FullName 'hideout.exe') -Destination $new -Force
$kept = $null
$placed = @(@{ path = $paths.Exe; sha256 = (Get-Sha (Join-Path $pick.FullName 'hideout.exe')) })
$installing = @()
foreach ($app in Get-ShippedApps) {
    $pf = Join-Path $pick.FullName "apps\$($app.Folder)"; $at = Get-AppPlace $paths $app
    if (Test-Path -LiteralPath (Join-Path $pf $app.Program)) { $installing += $app.Folder; $placed += @{ path = $at.Program; sha256 = (Get-Sha (Join-Path $pf $app.Program)) } }
    if (Test-Path -LiteralPath (Join-Path $pf 'module.toml')) { $placed += @{ path = $at.Manifest; sha256 = (Get-Sha (Join-Path $pf 'module.toml')) } }
}
try {
    if ($haveExe) { $kept = Save-Previous $paths $was '-rolled-back' -Apps @(Get-ShippedApps | ForEach-Object Folder) -Op rollback -Placed $placed -Installing $installing }
    Invoke-Fault 'rollback-after-save'
    Move-Item -LiteralPath $new -Destination $paths.Exe
    foreach ($app in Get-ShippedApps) {
        $at = Get-AppPlace $paths $app
        $from = Join-Path $pick.FullName "apps\$($app.Folder)"
        if (Test-Path -LiteralPath (Join-Path $from $app.Program)) {
            # The current program was moved into the rolled-back folder above; one left (no exe to keep it beside) is moved aside.
            if (Test-Path -LiteralPath $at.Program) { Move-Item -LiteralPath $at.Program -Destination ($at.Program + '.old-' + (New-Stamp)) }
            Install-File (Join-Path $from $app.Program) $at.Program
            Invoke-Fault 'rollback-after-app-program'
            if (Test-Path -LiteralPath (Join-Path $from 'module.toml')) { Install-File (Join-Path $from 'module.toml') $at.Manifest }
        } elseif ($kept -and (Test-Path -LiteralPath $at.Manifest)) {
            # That version had no such app: its manifest (kept in the rolled-back folder) goes too, so the hub offers nothing.
            Remove-Item -LiteralPath $at.Manifest -Force
            if (-not @(Get-ChildItem -LiteralPath $at.Dir -Force).Count) { Remove-Item -LiteralPath $at.Dir -Force }
        }
    }
    $newVer = if ($ver) { $ver } elseif ($was) { $was['Version'] } else { $null }
    $rec = [ordered]@{ App = $paths.Root + '\'; Exe = $paths.Exe; Version = $newVer; Shortcut = $(if ($was -and $null -ne $was['Shortcut']) { $was['Shortcut'] } else { 1 }) }
    Set-InstallerRecord $paths.InstallerKey $rec
} catch {
    # any step after the first live move: put the hub, the apps, their manifests and the record back as one set
    Undo-FailedSwap $paths $_
    Remove-Item -LiteralPath $new -Force -ErrorAction SilentlyContinue
    throw
}
Complete-Swap $paths
Say "rolled back to $($pick.Name); the exe it replaced is kept in $kept"
exit 0
} finally { Exit-SwapLock }
