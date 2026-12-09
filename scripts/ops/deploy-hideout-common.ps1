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
function Save-Previous($Paths, $Record, [string]$Note, [switch]$CopyExe, [string[]]$Apps = @()) {
    $ver = if ($Record -and $Record['Version']) { ($Record['Version'] -replace '[^\w.\-]', '_') } else { 'unknown' }
    $base = Join-Path $Paths.Previous ((Get-Date -Format 'yyyyMMdd-HHmmss') + "-$ver" + $Note)
    $dir = $base; $n = 1
    while (Test-Path -LiteralPath $dir) { $n++; $dir = "$base-$n" }
    $null = New-Item -ItemType Directory -Path $dir -Force
    # A running exe cannot be overwritten or deleted but can be renamed, so the move works while it runs.
    if ($CopyExe) { Copy-Item -LiteralPath $Paths.Exe -Destination (Join-Path $dir 'hideout.exe') }
    else { Move-Item -LiteralPath $Paths.Exe -Destination (Join-Path $dir 'hideout.exe') }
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
    $rec = if ($Record) { $Record } else { @{ App = $null; Exe = $null; Version = $null; Shortcut = $null } }
    ($rec | ConvertTo-Json) | Set-Content -LiteralPath (Join-Path $dir 'record.json') -Encoding UTF8
    $dir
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
