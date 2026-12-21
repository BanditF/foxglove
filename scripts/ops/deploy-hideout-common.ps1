# MIT. Shared by deploy-hideout.ps1 and rollback-hideout.ps1 (gap 1, "Put Hideout on the PC"). Dot-source it.
# Per user only: files under -Root, values under one HKCU key, one Start menu shortcut. No HKLM, no service,
# no system setting, no Startup entry (Start with Windows stays the user's own switch in the app).
. (Join-Path $PSScriptRoot 'ops-common.ps1')   # Start-Hidden / Invoke-Bounded: every child runs with no console window

$script:RealRegistryRoot = 'HKCU:\Software\Hideout'

function Resolve-DeployPaths {
    param([string]$Root, [string]$RegistryRoot, [string]$StartMenuDir, [string]$StartupDir)
    if (-not $Root) { $Root = Join-Path $env:LOCALAPPDATA 'Programs\Hideout' }
    if (-not $RegistryRoot) { $RegistryRoot = $script:RealRegistryRoot }
    if (-not $StartMenuDir) { $StartMenuDir = [Environment]::GetFolderPath('Programs') }
    if (-not $StartupDir) { $StartupDir = [Environment]::GetFolderPath('Startup') }
    if ($Root.StartsWith('\\') -or $Root.StartsWith('//') -or $Root -notmatch '^[A-Za-z]:[\\/]') { throw "-Root must be an absolute local path (the hub's trust rules refuse a UNC folder): $Root" }
    if ($RegistryRoot -notmatch '^HKCU:\\') { throw "-RegistryRoot must be under HKCU:\ (per user only): $RegistryRoot" }
    $full = [IO.Path]::GetFullPath($Root).TrimEnd('\')
    $i = Get-Item -LiteralPath $full -Force -ErrorAction SilentlyContinue
    if ($i -and ($i.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "-Root is a link (never followed): $full" }
    @{
        Root = $full; Exe = Join-Path $full 'hideout.exe'; Previous = Join-Path $full 'previous'
        InstallerKey = ($RegistryRoot.TrimEnd('\') + '\Installer')
        StartMenuLnk = Join-Path $StartMenuDir 'Hideout.lnk'; StartupLnk = Join-Path $StartupDir 'Hideout.lnk'
    }
}

# The record the MSI writes (crates/hideout/wix/hideout.wxs): App (folder, trailing backslash), Exe, Version, Shortcut=1.
function Get-InstallerRecord([string]$Key) {
    if (-not (Test-Path -LiteralPath $Key)) { return $null }
    $p = Get-ItemProperty -LiteralPath $Key
    $r = [ordered]@{}
    foreach ($n in 'App', 'Exe', 'Version', 'Shortcut') { $r[$n] = if ($null -ne $p.$n) { $p.$n } else { $null } }
    $r
}

function Set-InstallerRecord([string]$Key, $Record) {
    if (-not (Test-Path -LiteralPath $Key)) { $null = New-Item -Path $Key -Force }
    foreach ($n in 'App', 'Exe', 'Version') {
        if ($null -ne $Record[$n]) { Set-ItemProperty -LiteralPath $Key -Name $n -Value ([string]$Record[$n]) -Type String }
        else { Remove-ItemProperty -LiteralPath $Key -Name $n -ErrorAction SilentlyContinue }
    }
    if ($null -ne $Record['Shortcut']) { Set-ItemProperty -LiteralPath $Key -Name 'Shortcut' -Value ([int]$Record['Shortcut']) -Type DWord }
    else { Remove-ItemProperty -LiteralPath $Key -Name 'Shortcut' -ErrorAction SilentlyContinue }
}

function Get-LnkTarget([string]$Lnk) {
    if (-not (Test-Path -LiteralPath $Lnk)) { return $null }
    try { (New-Object -ComObject WScript.Shell).CreateShortcut($Lnk).TargetPath } catch { $null }
}

function Test-SameFile([string]$a, [string]$b) {
    (Test-Path -LiteralPath $a) -and (Test-Path -LiteralPath $b) -and
        ((Get-FileHash -LiteralPath $a -Algorithm SHA256).Hash -eq (Get-FileHash -LiteralPath $b -Algorithm SHA256).Hash)
}

# The apps that ship beside hideout.exe (shipped-apps.json): each in <Root>\apps\<folder>\, exactly its program and
# the repo's module.toml. Returns objects with Folder, Id, Crate, Workspace, Program, Mark, Manifest (absolute).
function Get-ShippedApps {
    $repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
    $j = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $PSScriptRoot 'shipped-apps.json') | ConvertFrom-Json
    foreach ($a in $j.apps) {
        if ($a.folder -notmatch '^[a-z][a-z0-9-]*$' -or $a.program -notmatch '^[A-Za-z0-9_.-]+\.exe$') { throw "shipped-apps.json: bad entry $($a.id)" }
        [pscustomobject]@{ Folder = $a.folder; Id = $a.id; Crate = $a.crate; Workspace = $a.workspace; Program = $a.program
                           Mark = $a.mark; Manifest = (Join-Path $repo $a.manifest) }
    }
}

# Where an app sits under the install folder.
function Get-AppPlace($Paths, $App) {
    $dir = Join-Path (Join-Path $Paths.Root 'apps') $App.Folder
    @{ Dir = $dir; Program = (Join-Path $dir $App.Program); Manifest = (Join-Path $dir 'module.toml') }
}

# True when the bytes are a Windows program: 'MZ' at the start and 'PE\0\0' where its header says (e_lfanew).
function Test-PeImage([byte[]]$Bytes) {
    if (-not $Bytes -or $Bytes.Length -lt 0x40 -or $Bytes[0] -ne 0x4D -or $Bytes[1] -ne 0x5A) { return $false }
    $at = [BitConverter]::ToInt32($Bytes, 0x3C)
    $at -ge 0x40 -and ($at + 4) -le $Bytes.Length -and $Bytes[$at] -eq 0x50 -and $Bytes[$at + 1] -eq 0x45 -and $Bytes[$at + 2] -eq 0 -and $Bytes[$at + 3] -eq 0
}

# True when the file is a Windows program whose bytes hold one of the marks (what hideout-workbench.exe keeps in
# itself, with its build's profile: deploy asks for the release one); a test program never does.
function Test-AppMark([string]$Exe, [string[]]$Mark) {
    try { $bytes = [IO.File]::ReadAllBytes($Exe) } catch { return $false }
    if (-not (Test-PeImage $bytes)) { return $false }
    $text = [Text.Encoding]::GetEncoding(28591).GetString($bytes)   # one char per byte
    foreach ($m in $Mark) { if ($m -and $text.Contains($m)) { return $true } }
    $false
}

# Puts the current exe (and its record) into previous\<stamp>-<version><note>\ . Previous folders are never deleted.
# -CopyExe copies the exe instead of moving it (it stays in place: only an app beside it changes). Every shipped app
# found beside it goes along to previous\...\apps\<folder>\, so the folder holds that version whole: the program of
# each app named in -Apps is moved (a running program can be renamed, not overwritten), any other is copied; its
# module.toml is copied.
#
# Interruption safety: before the first live move it writes <Root>\swap.json (op, the kept folder, what it moves, the
# old record); the caller removes it with Complete-Swap when the whole swap is done. A failure or a killed script
# leaves it, and Restore-Swap (both catch blocks, and the start of the next deploy/rollback) puts the set back.
# -Placed lists @{ path; sha256 } of every live file the swap is about to put in place (Restore-Swap replaces a live
# file only if it is missing or still that one); -Installing names the apps the swap installs (an app the kept folder
# lacks is moved aside on a restore). 'complete.marker' is written last: rollback only offers folders that have it
# (or the record.json that older folders ended with) and that Restore-Swap has not voided.
function Save-Previous($Paths, $Record, [string]$Note, [switch]$CopyExe, [string[]]$Apps = @(), [string]$Op = 'swap', [object[]]$Placed = @(), [string[]]$Installing = @()) {
    $ver = if ($Record -and $Record['Version']) { ($Record['Version'] -replace '[^\w.\-]', '_') } else { 'unknown' }
    $base = Join-Path $Paths.Previous ((Get-Date -Format 'yyyyMMdd-HHmmss') + "-$ver" + $Note)
    $dir = $base; $n = 1
    while (Test-Path -LiteralPath $dir) { $n++; $dir = "$base-$n" }
    $null = New-Item -ItemType Directory -Path $dir -Force
    $rec = if ($Record) { $Record } else { @{ App = $null; Exe = $null; Version = $null; Shortcut = $null } }
    # written whole to a temp name, then renamed: a kill never leaves half a swap.json
    $sw = Join-Path $Paths.Root 'swap.json'
    $had = @(foreach ($app in Get-ShippedApps) { $at = Get-AppPlace $Paths $app; if ((Test-Path -LiteralPath $at.Program) -or (Test-Path -LiteralPath $at.Manifest)) { $app.Folder } })   # apps already there
    ([ordered]@{ op = $Op; kept = $dir; copyExe = [bool]$CopyExe; apps = @($Apps); installing = @($Installing); had = $had; placed = @($Placed); record = $rec; started = (Get-Date -Format o) } | ConvertTo-Json -Depth 5) |
        Set-Content -LiteralPath ($sw + '.tmp') -Encoding UTF8
    Move-Item -LiteralPath ($sw + '.tmp') -Destination $sw -Force
    # A running exe cannot be overwritten or deleted but can be renamed, so the move works while it runs.
    if ($CopyExe) { Copy-Item -LiteralPath $Paths.Exe -Destination (Join-Path $dir 'hideout.exe') }
    else { Move-Item -LiteralPath $Paths.Exe -Destination (Join-Path $dir 'hideout.exe') }
    Invoke-Fault 'save-after-hub'
    $lic = Join-Path $Paths.Root 'LICENSE-hideout'
    if (Test-Path -LiteralPath $lic) { Copy-Item -LiteralPath $lic -Destination $dir }
    foreach ($app in Get-ShippedApps) {
        $at = Get-AppPlace $Paths $app
        if (-not (Test-Path -LiteralPath $at.Program) -and -not (Test-Path -LiteralPath $at.Manifest)) { continue }
        $to = Join-Path (Join-Path $dir 'apps') $app.Folder
        $null = New-Item -ItemType Directory -Path $to -Force
        if (Test-Path -LiteralPath $at.Manifest) { Copy-Item -LiteralPath $at.Manifest -Destination $to }
        if (Test-Path -LiteralPath $at.Program) {
            if ($Apps -contains $app.Folder) { Move-Item -LiteralPath $at.Program -Destination (Join-Path $to $app.Program) }
            else { Copy-Item -LiteralPath $at.Program -Destination (Join-Path $to $app.Program) }
        }
    }
    Invoke-Fault 'save-after-apps'
    ($rec | ConvertTo-Json) | Set-Content -LiteralPath (Join-Path $dir 'record.json') -Encoding UTF8
    Set-Content -LiteralPath (Join-Path $dir 'complete.marker') -Value 'complete' -Encoding ASCII
    $dir
}

# Test-only fault hook (needs FOXGLOVE_TEST_MODE=1 and FOXGLOVE_FAULT=<name>): throws, or with FOXGLOVE_FAULT_HANG=<flag
# file> creates that file and waits (at most 2 minutes) so a test can kill the script mid-swap. No effect otherwise.
function Invoke-Fault([string]$Name) {
    if ($env:FOXGLOVE_TEST_MODE -ne '1' -or $env:FOXGLOVE_FAULT -ne $Name) { return }
    if ($env:FOXGLOVE_FAULT_HANG) { Set-Content -LiteralPath $env:FOXGLOVE_FAULT_HANG -Value $Name; Start-Sleep -Seconds 120 }
    throw "test fault at $Name"
}

# A kept folder is whole when Save-Previous finished it (complete.marker; older folders ended with record.json).
function Test-KeptComplete([string]$Dir) {
    if (Test-Path -LiteralPath (Join-Path $Dir 'interrupted.marker')) { return $false }   # before the record.json fallback
    (Test-Path -LiteralPath (Join-Path $Dir 'hideout.exe') -PathType Leaf) -and
        ((Test-Path -LiteralPath (Join-Path $Dir 'complete.marker')) -or (Test-Path -LiteralPath (Join-Path $Dir 'record.json')))
}

# A stamp for names of files moved aside: seconds, milliseconds and 4 random hex digits, so two never collide.
function New-Stamp { (Get-Date -Format 'yyyyMMdd-HHmmss-fff') + '-' + (Get-Random -Maximum 65536).ToString('x4') }

# What to tell the user when a restore refuses and swap.json stays.
function Get-DiscardHint { "swap.json is at $script:SwapJsonPath. To discard it (only if you are sure the live files are right), delete $script:SwapJsonPath, then run again" }

function Get-Sha([string]$Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash }

# Puts $Src at $Dst (move, or copy with -Copy). A live $Dst is replaced only when it is the file the swap placed
# (its hash is in $Placed) and it is moved aside to <name>.interrupted-<stamp>, never overwritten or deleted; any
# other live file stops the restore (swap.json stays, so the next run tries again).
function Restore-File([string]$Src, [string]$Dst, $Placed, [switch]$Copy) {
    if (-not (Test-Path -LiteralPath $Src)) { return }
    if (Test-Path -LiteralPath $Dst) {
        if (Test-SameFile $Src $Dst) { return }
        if ((Get-Sha $Dst) -ne $Placed[$Dst.ToLowerInvariant()]) { throw "$Dst is neither the file this swap placed nor the kept one: not replaced. Quit Hideout and the Workbench, check the file, then run again. $(Get-DiscardHint)" }
        Move-Item -LiteralPath $Dst -Destination ($Dst + '.interrupted-' + (Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
    }
    $null = New-Item -ItemType Directory -Path (Split-Path -Parent $Dst) -Force
    if ($Copy) { Copy-Item -LiteralPath $Src -Destination $Dst } else { Move-Item -LiteralPath $Src -Destination $Dst }
}

# Undoes an unfinished swap from <Root>\swap.json as one set: the hub, each app program Save-Previous moved, every
# app manifest and the installer record go back to what the kept folder holds; an app the swap newly installed
# (the kept folder has none) is moved aside to *.old-<stamp>. Then the kept folder is voided (interrupted.marker) so
# rollback never offers it, and swap.json goes. Idempotent. Nothing is deleted but *.new leftovers and swap.json;
# anything else in the folder (user settings, other files) is untouched.
# Returns 'none' (nothing pending), 'restored', or 'unreadable' (swap.json or its kept folder was not usable: it is
# moved aside, nothing restored). Throws, keeping swap.json, if swap.json is not this install's or a live file is not
# the one the swap placed.
function Restore-Swap($Paths) {
    $f = Join-Path $Paths.Root 'swap.json'
    $script:SwapJsonPath = $f
    if (-not (Test-Path -LiteralPath $f)) { return 'none' }
    $stamp = New-Stamp
    $s = $null
    try { $s = Get-Content -Raw -Encoding UTF8 -LiteralPath $f | ConvertFrom-Json } catch {}
    if (-not $s -or -not $s.kept) { Move-Item -LiteralPath $f -Destination ($f + '.unreadable-' + $stamp); return 'unreadable' }
    # it must be this install's: the kept folder under <Root>\previous (no link), the record naming this exe
    $prev = [IO.Path]::GetFullPath($Paths.Previous).TrimEnd('\') + '\'
    $k = [IO.Path]::GetFullPath([string]$s.kept).TrimEnd('\')
    if (-not ($k + '\').StartsWith($prev, [StringComparison]::OrdinalIgnoreCase) -or ($k + '\').Length -le $prev.Length) { throw "swap.json is not this install's (its kept folder $k is not under $($Paths.Previous)); nothing restored, swap.json kept. $(Get-DiscardHint)" }
    if ($s.record -and $s.record.Exe -and ([string]$s.record.Exe -ine $Paths.Exe)) { throw "swap.json is not this install's (it names $($s.record.Exe), this is $($Paths.Exe)); nothing restored, swap.json kept. $(Get-DiscardHint)" }
    $ki = Get-Item -LiteralPath $k -Force -ErrorAction SilentlyContinue
    if (-not $ki -or -not $ki.PSIsContainer) { Move-Item -LiteralPath $f -Destination ($f + '.unreadable-' + $stamp); return 'unreadable' }
    if ($ki.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "swap.json's kept folder is a link (never followed): $k; nothing restored, swap.json kept. $(Get-DiscardHint)" }
    if (Test-Path -LiteralPath (Join-Path $k 'interrupted.marker')) { Remove-Item -LiteralPath $f -Force; return 'none' }   # already undone
    $placed = @{}
    foreach ($e in @($s.placed)) { if ($e -and $e.path) { $placed[([string]$e.path).ToLowerInvariant()] = [string]$e.sha256 } }
    Remove-Item -LiteralPath ($Paths.Exe + '.new') -Force -ErrorAction SilentlyContinue
    if (-not $s.copyExe) { Restore-File (Join-Path $k 'hideout.exe') $Paths.Exe $placed }
    foreach ($app in Get-ShippedApps) {
        $at = Get-AppPlace $Paths $app
        $from = Join-Path $k "apps\$($app.Folder)"
        Remove-Item -LiteralPath ($at.Program + '.new'), ($at.Manifest + '.new') -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $from) {
            Restore-File (Join-Path $from 'module.toml') $at.Manifest $placed -Copy
            if (@($s.apps) -contains $app.Folder) { Restore-File (Join-Path $from $app.Program) $at.Program $placed }
        } elseif (@($s.installing) -contains $app.Folder -and @($s.had) -notcontains $app.Folder) {
            foreach ($live in $at.Program, $at.Manifest) {
                if (-not (Test-Path -LiteralPath $live)) { continue }
                if ((Get-Sha $live) -ne $placed[$live.ToLowerInvariant()]) { throw "$live is not the file this swap placed: not moved. Quit Hideout and the Workbench, check the file, then run again. $(Get-DiscardHint)" }
                Move-Item -LiteralPath $live -Destination ($live + '.old-' + $stamp)
            }
        }
    }
    if ($s.record -and $s.record.Exe) {
        $r = [ordered]@{}; foreach ($n in 'App', 'Exe', 'Version', 'Shortcut') { $r[$n] = $s.record.$n }
        Set-InstallerRecord $Paths.InstallerKey $r
    }
    # void the kept folder: it is a copy of what is live again, and a rollback to it would read the missing parts as "removed"
    Set-Content -LiteralPath (Join-Path $k 'interrupted.marker') -Value 'undone by Restore-Swap' -Encoding ASCII
    Remove-Item -LiteralPath (Join-Path $k 'complete.marker') -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $f -Force
    'restored'
}

# Both catch blocks: undo the swap and say so, or say what to do when even that failed (swap.json stays then, and the
# next deploy or rollback finishes the undo).
function Undo-FailedSwap($Paths, $Err) {
    Write-Host "the swap failed: $($Err.Exception.Message)"
    try {
        $r = Restore-Swap $Paths
        if ($r -eq 'restored') { Write-Host 'the previous set (hub, apps, manifests, record) was put back. You can run the same command again.' }
        else { Write-Host 'no swap.json was written for this failure (it came before the first backup, or in a swap that keeps none), so the new hub or app may already be in place. Check Hideout; run deploy-hideout.ps1 again to finish the deploy, or rollback-hideout.ps1 to go back.' }
    } catch {
        Write-Host "putting the previous set back failed too: $($_.Exception.Message)"
        Write-Host "swap.json is kept. Quit Hideout and the Workbench, then run the command again: it finishes the undo first. To discard it (only if you are sure the live files are right), delete $(Join-Path $Paths.Root 'swap.json'), then run again."
    }
}

# Start of every real deploy/rollback: undo what a killed or failed swap left. Returns 'restored', 'unreadable' or 'none'.
# Throws (swap.json kept) when swap.json is not this install's or a live file is not the one the swap placed.
function Invoke-StartupRecovery($Paths, [switch]$WhatIf) {
    if (-not (Test-Path -LiteralPath (Join-Path $Paths.Root 'swap.json'))) { return 'none' }
    if ($WhatIf) { Write-Host 'note: an interrupted swap is pending (swap.json); a real run puts the previous set back first'; return 'none' }
    $r = Restore-Swap $Paths
    if ($r -eq 'restored') { Write-Host 'recovered: an interrupted swap was undone (previous exe, apps, manifests and record put back)' }
    elseif ($r -eq 'unreadable') { Write-Host 'found an unreadable swap.json (or its kept folder is gone); nothing restored. The file was moved aside as swap.json.unreadable-<stamp>.' }
    $r
}

# The swap went through: forget the recovery record. A swap.json that stays would make the next run undo this swap.
function Complete-Swap($Paths) {
    $f = Join-Path $Paths.Root 'swap.json'
    if (-not (Test-Path -LiteralPath $f)) { return }
    try { Invoke-Fault 'complete-swap'; Remove-Item -LiteralPath $f -Force -ErrorAction Stop }
    catch { throw "deployed, but $f could not be removed: delete it, or the next run undoes this deploy ($($_.Exception.Message))" }
}

# One deploy or rollback at a time per install folder (a named mutex held until the script ends). False when another
# one runs. A killed holder's mutex is taken over.
function Enter-SwapLock([string]$Root) {
    $h = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($Root.ToLowerInvariant()))).Replace('-', '').Substring(0, 16)
    $script:SwapMutex = New-Object System.Threading.Mutex($false, "Local\HideoutSwap-$h")
    $got = try { $script:SwapMutex.WaitOne(0) } catch [System.Threading.AbandonedMutexException] { $true }
    if (-not $got) { $script:SwapMutex.Dispose(); $script:SwapMutex = $null }
    $got
}

# Gives the lock back (the scripts call it in a finally, so a run with & in a long-lived shell does not keep it).
function Exit-SwapLock {
    if ($script:SwapMutex) { try { $script:SwapMutex.ReleaseMutex() } catch {}; $script:SwapMutex.Dispose(); $script:SwapMutex = $null }
}

# Copies one file into place by way of <file>.new, checked against its source first. A program already there must have
# been moved away (Save-Previous) before.
function Install-File([string]$From, [string]$To) {
    $null = New-Item -ItemType Directory -Path (Split-Path -Parent $To) -Force
    $new = $To + '.new'
    Copy-Item -LiteralPath $From -Destination $new -Force
    if (-not (Test-SameFile $From $new)) { Remove-Item -LiteralPath $new -Force; throw "the copy of $From does not match it; $To was not changed" }
    Move-Item -LiteralPath $new -Destination $To -Force
}

function New-StartMenuShortcut([string]$Lnk, [string]$Exe, [string]$WorkDir) {
    $null = New-Item -ItemType Directory -Path (Split-Path -Parent $Lnk) -Force
    $s = (New-Object -ComObject WScript.Shell).CreateShortcut($Lnk)
    $s.TargetPath = $Exe; $s.WorkingDirectory = $WorkDir; $s.Save()
}
