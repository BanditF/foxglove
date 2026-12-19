# MIT. On-call's install of Hideout's OWN copy of the picture and video maker (ComfyUI), plan G4a.
# NOT part of the app and never run by it. Run by On-call only AFTER the user's own yes, through the Hub,
# for each download: the exact file, source and size lines this script prints (-Plan) are the ones put to the user.
#
#   powershell -File tools\comfyui-install.ps1                      # dry run (same as -Plan): prints the questions, checks what is here, changes nothing
#   powershell -File tools\comfyui-install.ps1 -Probe -Apply        # offline probe: which locked parts uv's cache lacks (no network; a scratch folder under the root)
#   powershell -File tools\comfyui-install.ps1 -Yes lock -Apply     # after Q-D0's typed yes from the owner: lock the install folder's access list (a system security change)
#   powershell -File tools\comfyui-install.ps1 -Yes archive -Apply  # after Q-D1's yes: fetch the archive, check it, unpack it, set up the environment OFFLINE
#   powershell -File tools\comfyui-install.ps1 -Yes wheels -Apply   # after Q-D2's yes: the same environment step with the network, for the parts the cache lacks
#   powershell -File tools\comfyui-install.ps1 -Yes <download id> -Apply   # after Q-D3's yes: one model file (ids: comfyui.toml [[download]]; Q-D3 to Q-D12 are the files in the pin's order)
#
# What it does and never does:
# - Dry run by default: nothing is written, downloaded or run until -Apply (it only locates uv, it does not run it). -Plan always
#   wins: `-Plan -Apply` is still a dry run.
# - Reads the pin and the lock from the repo (crates\hideout-workbench\runtimes\comfyui.toml, comfyui-lock.txt); the lock's
#   hash must be the one the pin names. Writes only under the pin's root (default C:\AI\runtimes\hideout\comfyui), the model
#   folder for a model file, and the model record. Never touches C:\AI\runtimes\comfyui (Thicket's copy). Never starts ComfyUI.
# - Confined: the install root, the model folder and the model record may be ONLY C:\AI\runtimes\hideout\comfyui, C:\AI\image-models and
#   C:\AI\config\model-downloads.json (or a test's scratch folder under <repo>\target\test-scratch); the pin's own root and models must be
#   those two, so neither the data nor a flag can aim a delete anywhere else. Never deletes through a link or junction.
# - Refuses any host that is not BOTH in the pin data and in $HardAllow below (the script's own
#   list: a changed pin file can't widen it); https only; at most 5 redirects, each host checked; never sends a credential;
#   never logs a URL with a query (the log says host and file name only).
# - The archive's SHA-256 is checked BEFORE anything is unpacked; a mismatch deletes the download and keeps nothing. The
#   unpack skips `..` and Windows-reserved names (Thicket's guard) and goes to app.new, then swaps.
# - Never overwrites an existing different version: a folder of another commit is refused, and so is an app folder with no
#   record AND no main.py. An app folder with main.py and no record is a half-finished earlier run of THIS commit (the folder
#   is named for it): it is resumed, the app replaced. The same commit again needs -Reinstall, and then keeps .venv, user,
#   input, output and temp, as Thicket does. If an earlier swap did not finish, _kept is left alone and the script refuses.
# - uv: every `uv pip install` line carries --require-hashes and --only-binary :all: (no build step runs, so no unhashed build
#   requirement is fetched; the lock's hashes; --index-strategy unsafe-best-match with the
#   extra torch index is safe ONLY with it). Python is found, never downloaded. -Yes wheels is the only run without --offline.
# - Every child is started with no console window and ends by -ChildTimeoutSec (1800). Below-normal priority; held (exit 3)
#   while a game runs (scripts\ops\game-check.ps1).
# - The folder lock (-Yes lock, Q-D0): C:\AI lets other accounts write (Authenticated Users, the Codex sandbox account), and Hideout
#   starts the programs inside the install root, so before the archive or the environment step the root's access list must allow
#   only the current user, SYSTEM and Administrators (inheritance off). It changes the access list of ONLY the install root, prints
#   exactly what it changes first, and runs only with -Yes lock -Apply. On-call runs it only with the owner's typed yes. The archive
#   and environment steps refuse until the root is locked. It checks EVERY folder from the drive root down first and refuses (changing
#   nothing, printing the folder to move the install root to) when one is a junction or link, is owned by another account, or can be
#   deleted, renamed or re-permissioned by another account: a locked folder can be renamed away through an ancestor. It edits no
#   ancestor's access list. In test mode it prints what it would change and calls nothing.
# Exit: 0 done or dry run, 2 refused (pin, host, path, version), 3 held (game), 4 checksum mismatch, 5 a step failed.
[CmdletBinding()]
param(
    [switch]$Plan,
    [switch]$Probe,
    [switch]$Apply,
    [switch]$Reinstall,
    [string[]]$Yes = @(),
    [string]$PinFile,               # default: the repo's runtimes folder, comfyui.toml
    [string]$LockFile,              # default: the repo's runtimes folder, comfyui-lock.txt
    [string]$RootOverride,          # tests only: a scratch folder under <repo>	arget	est-scratch (anything else is refused)
    [string]$ModelsOverride,        # tests only: a scratch folder under <repo>	arget	est-scratch (anything else is refused)
    [string]$Uv,                    # default: %USERPROFILE%\.local\bin\uv.exe, else uv on PATH
    [string]$ArchiveFile,           # a local copy of the archive (still checked against the pin's SHA-256): no download
    [string]$ModelRecord = 'C:\AI\config\model-downloads.json',
    [int]$ChildTimeoutSec = 1800,
    [string]$OpsScripts             # default: scripts\ops of this repo
)
$ErrorActionPreference = 'Stop'
# Default deny (#1855): the parameters that exist only for tests are refused unless test mode is on (any non-empty FOXGLOVE_TEST_MODE),
# before anything is read, dot-sourced or written. A test that forgets the variable gets this refusal, not a real folder or a real host.
if ([string]::IsNullOrEmpty($env:FOXGLOVE_TEST_MODE)) {
    $testOnly = @($PSBoundParameters.Keys | Where-Object { $_ -in 'RootOverride', 'ModelsOverride', 'Uv', 'ArchiveFile', 'OpsScripts', 'PinFile', 'LockFile' })
    if ($PSBoundParameters.ContainsKey('ModelRecord') -and $ModelRecord -ine 'C:\AI\config\model-downloads.json') { $testOnly += 'ModelRecord' }
    if ($testOnly.Count -gt 0) {
        Write-Output ("refused: -{0} exist only for tests and work only when FOXGLOVE_TEST_MODE is set (scripts\ops\test-guard.ps1); nothing was read or written. Next step: run it again without them" -f ($testOnly -join ', -'))
        exit 2
    }
}
$here = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
if (-not $PinFile) { $PinFile = Join-Path $here '..\crates\hideout-workbench\runtimes\comfyui.toml' }
if (-not $LockFile) { $LockFile = Join-Path $here '..\crates\hideout-workbench\runtimes\comfyui-lock.txt' }
if (-not $OpsScripts) { $OpsScripts = Join-Path $here '..\scripts\ops' }
. (Join-Path $OpsScripts 'ops-common.ps1')   # Invoke-Bounded / Start-OpsJob: every child below runs with no console window
. (Join-Path $OpsScripts 'test-guard.ps1')   # test mode (FOXGLOVE_TEST_MODE=1): only a fake host and a fake downloader, never a connection

# The hosts this script will ever talk to, in code. A host must be here AND in the pin data. `*.` = one or more labels under it.
$HardAllow = @('github.com', 'codeload.github.com', 'pypi.org', 'files.pythonhosted.org', 'download.pytorch.org', 'huggingface.co', '*.huggingface.co', '*.hf.co')
if (Test-NetworkTestMode) { $HardAllow += @('fake.test', '*.fake.test') }   # test mode only: the fake host a test's pin names (the guard still serves it from the test's own downloader)
# The install's steps, in order, as one list. The Workbench's own install (route_comfy::setup::Step::ALL) does the same steps, and a
# test fails when the two lists differ. root = the install folder is acceptable (Assert-RootLocked); archive = get the zip; verify = its
# SHA-256 against the pin; unpack = Expand-Guarded; swap = app.new becomes app; python/venv/lock/requirements = uv; beside = the files
# beside the app; record = install.json; check = the record describes what is on the disk.
$InstallSteps = @('root', 'archive', 'verify', 'unpack', 'swap', 'python', 'venv', 'lock', 'requirements', 'beside', 'record', 'check')
$script:LogFile = $null
$script:Dry = (-not $Apply) -or $Plan   # -Plan wins over -Apply

function Write-Log([string]$Text) {
    $line = '{0} {1}' -f (Get-Date -Format s), $Text
    Write-Host $line
    if ($script:LogFile) { try { Add-Content -Encoding UTF8 -LiteralPath $script:LogFile -Value $line } catch {} }
}
function Stop-Script([int]$Code, [string]$Text) {
    if ($Code -ne 0) { Write-Log "STOP ($Code): $Text" } else { Write-Log $Text }
    if ($script:Applied) { Stop-OpsJob -Status $(if ($Code -eq 0) { 'ok' } else { 'failed' }) -Text $Text -Code $Code }
    exit $Code
}
function Refuse([string]$Text) { Stop-Script 2 "refused: $Text" }

# ---- the pin: a small reader for exactly the TOML subset comfyui.toml uses ----
function ConvertFrom-TomlValue([string]$v) {
    $v = $v.Trim()
    if ($v -match '^"((?:[^"\\]|\\.)*)"$') { return ($Matches[1] -replace '\\(["\\])', '$1') }
    if ($v -match "^'([^']*)'$") { return $Matches[1] }
    if ($v -match '^-?\d+$') { return [long]$v }
    if ($v -eq 'true') { return $true }
    if ($v -eq 'false') { return $false }
    if ($v -match '^\[(.*)\]$') {
        $items = @()
        foreach ($m in [regex]::Matches($Matches[1], '"((?:[^"\\]|\\.)*)"|''([^'']*)''')) { $items += $(if ($m.Groups[1].Success) { $m.Groups[1].Value } else { $m.Groups[2].Value }) }
        return , $items
    }
    throw "pin: can't read value: $v"
}
function Read-Pin([string]$Path) {
    $pin = @{ Pin = @{}; Install = @{}; Downloads = @(); VideoModels = @() }
    $cur = $pin; $section = ''; $pending = ''
    foreach ($raw in (Get-Content -LiteralPath $Path -Encoding UTF8)) {
        $line = $raw.Trim()
        if ($pending) { $pending += ' ' + $line; if ($line -notmatch '\]$') { continue }; $line = $pending; $pending = '' }
        if ($line -eq '' -or $line.StartsWith('#')) { continue }
        if ($line -eq '[pin]') { $cur = $pin.Pin; $section = 'pin'; continue }
        if ($line -eq '[install]') { $cur = $pin.Install; $section = 'install'; continue }
        if ($line -eq '[[download]]') { $d = @{}; $pin.Downloads += , $d; $cur = $d; $section = 'download'; continue }
        if ($line -eq '[[video_model]]') { $m = @{}; $pin.VideoModels += , $m; $cur = $m; $section = 'video_model'; continue }
        if ($line -match '^\[') { throw "pin: unknown section $line" }
        if ($line -notmatch '^([A-Za-z0-9_]+)\s*=\s*(.*)$') { throw "pin: can't read line: $line" }
        $key = $Matches[1]; $val = $Matches[2]
        if ($val.StartsWith('[') -and $val -notmatch '\]$') { $pending = "$key = $val"; continue }
        $cur[$key] = ConvertFrom-TomlValue $val
    }
    $pin
}
function Read-Top([string]$Path) {
    # top-level keys (before the first section): root, image_models, download_hosts, address
    $top = @{}
    foreach ($raw in (Get-Content -LiteralPath $Path -Encoding UTF8)) {
        $line = $raw.Trim()
        if ($line.StartsWith('[')) { break }
        if ($line -eq '' -or $line.StartsWith('#')) { continue }
        if ($line -match '^([A-Za-z0-9_]+)\s*=\s*(.*)$') { $k = $Matches[1]; $v = $Matches[2]; $top[$k] = ConvertFrom-TomlValue $v }
    }
    $top
}
function Test-HostIn([string]$H, [string[]]$List) {
    foreach ($a in $List) {
        if ($a.StartsWith('*.')) { $s = $a.Substring(2); if ($H.EndsWith('.' + $s) -and $H.Length -gt $s.Length + 1) { return $true } }
        elseif ($a -eq $H) { return $true }
    }
    $false
}
function Test-PlainHost([string]$H) { $H -cmatch '^(\*\.)?([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$' }
function Assert-RootOk([string]$P, [string]$What) {
    $low = $P.ToLowerInvariant()
    if ($P -notmatch '^[A-Za-z]:\\' -or $P.Contains('/') -or $P.Contains('%') -or $P.Contains('..') -or $low.Contains('\appdata\') -or $low.EndsWith('\appdata') -or $low.Contains('\\') ) {
        Refuse "$What is not an absolute folder outside AppData"
    }
}
$AllowedRoot = 'C:\AI\runtimes\hideout\comfyui'; $AllowedModels = 'C:\AI\image-models'; $AllowedRecord = 'C:\AI\config\model-downloads.json'
$ScratchTop = [IO.Path]::GetFullPath((Join-Path $here '..\target\test-scratch')).TrimEnd('\') + '\'
function Assert-Confined([string]$P, [string]$Allowed, [string]$What, [string]$Flag) {
    Assert-RootOk $P $What
    $full = [IO.Path]::GetFullPath($P)
    if ($full.TrimEnd('\') -ieq $Allowed -or $full.StartsWith($ScratchTop, [StringComparison]::OrdinalIgnoreCase)) { return }
    Refuse "$What is $P, but this script works only in $Allowed (or a test's scratch folder under $ScratchTop). Next step: run it again without $Flag, with the shipped comfyui.toml"
}
function Assert-HostOk([string]$H, [string[]]$PinHosts) {
    if (-not (Test-PlainHost $H) -or -not (Test-HostIn $H $HardAllow) -or -not (Test-HostIn $H $PinHosts)) { Refuse "host $H is not in the pin data and this script's list" }
}
function Format-Size([long]$B) { if ($B -le 0) { 'not known before it starts' } else { '{0:N2} GB ({1:N0} bytes)' -f ($B / 1e9), $B } }

# ---- load and check the pin ----
$top = Read-Top $PinFile
$cfg = Read-Pin $PinFile
$p = $cfg.Pin; $inst = $cfg.Install
$downloadHosts = @($top.download_hosts)
if ($top.id -ne 'comfyui') { Refuse 'the pin is not comfyui' }
if ($top.root -ine $AllowedRoot) { Refuse "the pin's root is $($top.root), not ${AllowedRoot}: the data can't move the install. Next step: restore comfyui.toml" }
if ($top.image_models -ine $AllowedModels) { Refuse "the pin's image_models is $($top.image_models), not $AllowedModels. Next step: restore comfyui.toml" }
$root = if ($RootOverride) { $RootOverride } else { $top.root }
$models = if ($ModelsOverride) { $ModelsOverride } else { $top.image_models }
Assert-Confined $root $AllowedRoot 'the install root' '-RootOverride'
Assert-Confined $models $AllowedModels 'the model folder' '-ModelsOverride'
Assert-Confined $ModelRecord $AllowedRecord 'the model record' '-ModelRecord'
if ($p.commit -cnotmatch '^[0-9a-f]{40}$' -or $p.folder -ne $p.commit.Substring(0, 12)) { Refuse 'commit/folder' }
if ($p.archive_sha256 -cnotmatch '^[0-9a-f]{64}$' -or $p.lock_sha256 -cnotmatch '^[0-9a-f]{64}$') { Refuse 'a hash in the pin is not 64 lowercase hex' }
if ($p.archive_file -cne ($p.commit + '.zip') -or -not $p.archive.EndsWith('/' + $p.archive_file)) { Refuse 'archive is not this commit''s zip' }
foreach ($h in @($p.archive_hosts) + @($p.wheel_hosts) + @($downloadHosts)) { if (-not (Test-PlainHost $h)) { Refuse "host $h in the pin is not a plain DNS name" } }
function Get-UrlHost([string]$Url) {
    if (($Url -cmatch '^https://([a-z0-9.-]+)/[A-Za-z0-9._~/%+-]+$') -and -not $Url.Contains('..')) { return $Matches[1] }
    Refuse 'a pinned address is not a plain https address'
}
Assert-HostOk (Get-UrlHost $p.archive) @($p.archive_hosts)
Assert-HostOk (Get-UrlHost $p.torch_index) @($p.wheel_hosts)
foreach ($d in $cfg.Downloads) {
    if ($d.id -cnotmatch '^[a-z0-9-]{1,48}$' -or $d.file -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._-]{0,199}$' -or $d.folder -cnotmatch '^[A-Za-z0-9_-]{1,64}$' -or
        $d.revision -cnotmatch '^[0-9a-f]{40}$' -or $d.sha256 -cnotmatch '^[0-9a-f]{64}$' -or $d.bytes -le 0 -or $d.repo -cnotmatch '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$' -or $d.path -cnotmatch '^[A-Za-z0-9._/-]+$' -or $d.path.Contains('..')) {
        Refuse "download entry $($d.id) is odd"
    }
    if (@($inst.model_folders) -notcontains $d.folder) { Refuse "download $($d.id) is not in a model folder" }
    if ($d.gated -eq $true) { Refuse "download $($d.id) wants a sign-in: not supported, nothing is fetched" }
    $d.url = "https://huggingface.co/$($d.repo)/resolve/$($d.revision)/$($d.path)"
    Assert-HostOk (Get-UrlHost $d.url) @($downloadHosts)
}
# every line a person reads is one line of printable ASCII (no newline, control or non-ASCII character)
foreach ($d in $cfg.Downloads) {
    foreach ($k in 'ask', 'note', 'title', 'licence') { if ($d.ContainsKey($k) -and ([string]$d[$k]) -cnotmatch '^[ -~]*$') { Refuse "download $($d.id) $k is not one line of plain text" } }
}
foreach ($m in $cfg.VideoModels) {
    foreach ($k in 'title', 'licence', 'licence_note') { if ($m.ContainsKey($k) -and ([string]$m[$k]) -cnotmatch '^[ -~]*$') { Refuse "video model $($m.id) $k is not one line of plain text" } }
}
# a video model names only files this pin lists; the script itself never names a model or a file
foreach ($m in $cfg.VideoModels) {
    foreach ($f in @($m.files)) { if (-not ($cfg.Downloads | Where-Object { $_.id -ceq $f })) { Refuse "video model $($m.id) names $f, which is not a download in the pin" } }
}
if (-not (Test-Path -LiteralPath $LockFile)) { Refuse 'the lock file is missing' }
function Get-LockHash([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $nl = [Array]::IndexOf($bytes, [byte]10)
    if ($nl -lt 0) { return '' }
    $body = New-Object 'System.Collections.Generic.List[byte]'
    for ($i = $nl + 1; $i -lt $bytes.Length; $i++) { if ($bytes[$i] -ne 13) { $body.Add($bytes[$i]) } }
    $sha = [Security.Cryptography.SHA256]::Create()
    (($sha.ComputeHash($body.ToArray()) | ForEach-Object { $_.ToString('x2') }) -join '')
}
if ((Get-LockHash $LockFile) -ne $p.lock_sha256) { Refuse 'the lock is not the one the pin names (SHA-256 differs)' }

$dir = Join-Path $root $p.folder
$app = Join-Path $dir 'app'
$work = Join-Path $root 'work'
$dl = Join-Path $root '_download'
$recordPath = Join-Path $dir 'install.json'

# ---- small helpers ----
function Get-Sha256([string]$Path) {
    $sha = [Security.Cryptography.SHA256]::Create()
    $fs = [IO.File]::OpenRead($Path)
    try { (($sha.ComputeHash($fs) | ForEach-Object { $_.ToString('x2') }) -join '') } finally { $fs.Dispose() }
}
function Find-Uv {
    if ($Uv) { return $Uv }
    $c = Join-Path $env:USERPROFILE '.local\bin\uv.exe'
    if (Test-Path -LiteralPath $c) { return $c }
    $g = Get-Command uv -ErrorAction SilentlyContinue
    if ($g) { return $g.Source }
    $null
}
function Invoke-Uv([string[]]$UvArgs, [switch]$Quiet) {
    # one uv call: hidden, bounded; the exact line goes to the log (no URLs with queries are ever in it)
    Write-Log ("uv " + ($UvArgs -join ' '))
    $env:UV_NO_CONFIG = '1'; $env:UV_PYTHON_DOWNLOADS = 'never'
    if ((Test-NetworkTestMode) -and -not (Test-UnderScratch $script:UvExe $ScratchTop)) { Stop-Script 2 'refused: test mode runs only a fake uv under the test scratch folder; tests never reach a real host' }   # a real uv can reach pypi
    try { $r = Invoke-Bounded -File $script:UvExe -Arguments $UvArgs -TimeoutSec $ChildTimeoutSec } finally { Remove-Item Env:UV_NO_CONFIG, Env:UV_PYTHON_DOWNLOADS -ErrorAction SilentlyContinue }
    $r
}
function Get-LinkFreeFiles([string]$Top, [string[]]$SkipNames = @()) {
    # Every file under $Top, never following a link or junction (the first one met is left in $script:LinkSeen).
    $found = New-Object 'System.Collections.Generic.List[IO.FileInfo]'
    $stack = New-Object 'System.Collections.Generic.Stack[string]'
    $stack.Push($Top)
    while ($stack.Count -gt 0) {
        $d = New-Object IO.DirectoryInfo ($stack.Pop())
        foreach ($i in $d.GetFileSystemInfos()) {
            if ($i.Attributes -band [IO.FileAttributes]::ReparsePoint) { if (-not $script:LinkSeen) { $script:LinkSeen = $i.FullName }; continue }
            if ($i -is [IO.DirectoryInfo]) { if ($SkipNames -notcontains $i.Name) { $stack.Push($i.FullName) } } else { $found.Add($i) }
        }
    }
    , $found
}
function Assert-NoLinks([string]$Top, [string[]]$SkipNames = @()) {
    # Refuses (exit 2) when $Top, or anything under it, is a link or junction: a recursive delete must never go through one.
    if (-not (Test-Path -LiteralPath $Top)) { return }
    $fix = 'Next step: remove the link by hand (rmdir on the link itself, never del /s), then run this again'
    if ((Get-Item -LiteralPath $Top -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { Refuse "$Top is a link or junction; this script never deletes through one. $fix" }
    $script:LinkSeen = $null
    $null = Get-LinkFreeFiles $Top $SkipNames
    if ($script:LinkSeen) { Refuse "$($script:LinkSeen) is a link or junction inside a folder this script would delete. $fix" }
}
function Remove-Tree([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    Assert-NoLinks $Path
    Remove-Item -LiteralPath $Path -Recurse -Force
}
function Get-Free([string]$Path) {
    try { $r = [IO.Path]::GetPathRoot($Path); ([IO.DriveInfo]$r).AvailableFreeSpace } catch { -1 }
}

# ---- the install root's access list (a system security change: only with the owner's typed yes, -Yes lock -Apply) ----
$SidSystem = 'S-1-5-18'; $SidAdmins = 'S-1-5-32-544'
function Get-LockPlanText {
    $me = try { [Security.Principal.WindowsIdentity]::GetCurrent().Name } catch { 'the current user' }
    "turn off inheritance on $root, remove every other account's access to it and to what inherits from it (today that includes Authenticated Users and the Codex sandbox account), and give Full control to only: $me, SYSTEM and Administrators. It changes no other folder's access list"
}
function Test-RootLocked([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return $false }
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $acl = Get-Acl -LiteralPath $Path
    if (-not $acl.AreAccessRulesProtected) { return $false }
    foreach ($r in $acl.Access) {
        if ($r.AccessControlType -ne 'Allow') { continue }
        $sid = try { $r.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value } catch { '' }
        if ($sid -notin @($me, $SidSystem, $SidAdmins)) { return $false }
    }
    $true
}
# The whole path matters: Windows renames a folder with Delete on it (or DeleteChild on its parent), whatever the ACLs inside say,
# so another account that can delete C:\AI, C:\AI\runtimes or C:\AI\runtimes\hideout can move the locked folder away and plant its
# own python.exe at the pinned path. So every component from the drive root down is read, and the lock is applied ONLY when none
# is a junction or link, none is owned by another account, and no folder above the root lets another account delete, rename or
# re-permission it. Otherwise it refuses and prints where the install root must move to. It never edits an ancestor's access list.
$HazardMask = 0x10000 -bor 0x40 -bor 0x40000 -bor 0x80000 -bor 0x10000000   # Delete, DeleteChild, ChangePermissions, TakeOwnership, GenericAll
function Get-TrustedSids { @([Security.Principal.WindowsIdentity]::GetCurrent().User.Value, $SidSystem, $SidAdmins, 'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464') }
function Get-ChainPaths([string]$Path) {
    $full = [IO.Path]::GetFullPath($Path).TrimEnd('\')
    $parts = @($full.Split('\'))
    $acc = $parts[0] + '\'
    $out = @($acc)
    for ($i = 1; $i -lt $parts.Count; $i++) { $acc = Join-Path $acc $parts[$i]; $out += $acc }
    $out
}
function Get-ChainFacts([string]$Path) {
    # One fact per component, drive root first, the root last: Path, Exists, Reparse, Owner, OwnerTrusted, Others (accounts that are not
    # trusted and the rights they hold ON this folder: Name, Mask). Test mode reads a fake chain from FOXGLOVE_TEST_CHAIN (a JSON file) or none.
    if (Test-NetworkTestMode) {
        if ([string]::IsNullOrEmpty($env:FOXGLOVE_TEST_CHAIN)) { return $null }
        return @(Get-Content -Raw -LiteralPath $env:FOXGLOVE_TEST_CHAIN -Encoding UTF8 | ConvertFrom-Json)
    }
    $trusted = Get-TrustedSids
    $facts = @()
    foreach ($c in (Get-ChainPaths $Path)) {
        if (-not (Test-Path -LiteralPath $c)) { $facts += [pscustomobject]@{ Path = $c; Exists = $false; Reparse = $false; Owner = ''; OwnerTrusted = $true; Others = @() }; continue }
        $item = Get-Item -LiteralPath $c -Force
        $acl = Get-Acl -LiteralPath $c
        $ownerSid = try { $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value } catch { '' }
        $others = @()
        foreach ($r in $acl.Access) {
            if ($r.AccessControlType -ne 'Allow') { continue }
            if (([int]$r.PropagationFlags -band 2) -ne 0) { continue }   # InheritOnly: not on this folder
            $sid = try { $r.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value } catch { $r.IdentityReference.Value }
            if ($sid -in $trusted) { continue }
            $others += [pscustomobject]@{ Name = [string]$r.IdentityReference.Value; Mask = [int]$r.FileSystemRights }
        }
        $facts += [pscustomobject]@{ Path = $c; Exists = $true; Reparse = [bool]($item.Attributes -band [IO.FileAttributes]::ReparsePoint); Owner = $acl.Owner; OwnerTrusted = ($ownerSid -in $trusted); Others = $others }
    }
    $facts
}
function Get-ChainProblems($Facts) {
    # pure: Hard = a junction or link, or a foreign owner (refuse, never fixable here); Above = a folder above the root another account can delete or re-permission
    $hard = @(); $above = @()
    $n = @($Facts).Count
    for ($i = 0; $i -lt $n; $i++) {
        $f = @($Facts)[$i]
        if (-not $f.Exists) { continue }
        if ($f.Reparse) { $hard += "$($f.Path) is a junction or link" }
        if (-not $f.OwnerTrusted) { $hard += "$($f.Path) is owned by $($f.Owner), not by this user, SYSTEM or Administrators" }
        if ($i -lt $n - 1) {
            foreach ($o in @($f.Others)) { if (([int]$o.Mask -band $HazardMask) -ne 0) { $above += "$($f.Path) lets $($o.Name) delete, rename or re-permission it" } }
        }
    }
    [pscustomobject]@{ Hard = $hard; Above = $above }
}
function Get-MoveText {
    $to = Join-Path $env:USERPROFILE 'ai-runtimes\comfyui'
    "the install root must move under a path only this user, SYSTEM and Administrators can change. Use $to (inside the user's own profile folder, not under AppData). That changes the pin's root and this script's allowed root, in a separate change; nothing was changed here. Or have an administrator remove Delete and permission rights for the accounts named above on exactly those folders, then run this again"
}
function Assert-ChainSafe($Facts) {
    $prob = Get-ChainProblems $Facts
    foreach ($x in @($prob.Hard) + @($prob.Above)) { Write-Log "lock: $x" }
    if (@($prob.Hard).Count -gt 0) { Refuse ("a folder on the way to $root is a junction, a link or owned by another account, so it can't be made safe by this script. Next step: " + (Get-MoveText)) }
    if (@($prob.Above).Count -gt 0) { Refuse ("another account can delete or rename a folder above $root, so locking only $root would not keep a planted program out. Next step: " + (Get-MoveText)) }
}
function Assert-RootLocked {
    if (Test-NetworkTestMode) { return }   # tests use scratch folders and never touch an access list
    Assert-ChainSafe (Get-ChainFacts $root)
    if (-not (Test-RootLocked $root)) { Refuse "the install folder $root can be written by other accounts. Next step: the owner's typed yes to Q-D0, then run -Yes lock -Apply; nothing was changed" }
}
function Lock-Root {
    Write-Log ("lock: this will first check every folder from the drive root down to $root, and then " + (Get-LockPlanText))
    $facts = Get-ChainFacts $root
    if ($null -ne $facts) { Assert-ChainSafe $facts }   # refuses (exit 2) before anything is changed
    if (Test-NetworkTestMode) { Write-Log $(if ($null -ne $facts) { 'lock: the whole path is safe; test mode, print only: no access list was changed' } else { 'lock: test mode, print only: no access list was read or changed' }); return }
    New-Item -ItemType Directory -Force $root | Out-Null
    Assert-ChainSafe (Get-ChainFacts $root)   # again with the root there: it must not be a link or foreign-owned
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true, $false)   # no inheritance, no copy of the inherited entries
    $flags = [Security.AccessControl.InheritanceFlags]'ContainerInherit,ObjectInherit'
    $none = [Security.AccessControl.PropagationFlags]::None
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().User
    foreach ($sid in @($me, (New-Object Security.Principal.SecurityIdentifier($SidSystem)), (New-Object Security.Principal.SecurityIdentifier($SidAdmins)))) {
        $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid, 'FullControl', $flags, $none, 'Allow')))
    }
    Set-Acl -LiteralPath $root -AclObject $acl
    if (-not (Test-RootLocked $root)) { Stop-Script 5 "the access list of $root did not take" }
    Write-Log "lock: done, $root now allows only the current user, SYSTEM and Administrators"
}

# ---- the questions put to the user, through the Hub (one yes each) ----
function Get-Questions {
    $q = @()
    $q += @{ Id = 'Q-D0'; Yes = 'lock'; Text = "SYSTEM SECURITY CHANGE, needs the owner's typed yes: may On-call lock the picture and video maker's folder? Other accounts on this PC can write under C:\AI today, and Hideout will start programs from this folder, so its access list must be closed first. Before changing anything it checks every folder from the drive root down, and it REFUSES, changing nothing, if one is a junction or link, is owned by another account, or can be deleted, renamed or re-permissioned by another account (today C:\AI, C:\AI\runtimes and C:\AI\runtimes\hideout can), and then prints the folder to move the install to. Only when the whole path is safe will it $(Get-LockPlanText)." }
    $archiveSize = if ($p.archive_bytes -gt 0) { Format-Size $p.archive_bytes } else { 'not known before it starts (GitHub does not say; an archive like this is tens of MB)' }
    $q += @{ Id = 'Q-D1'; Yes = 'archive'; Text = "May On-call download the picture and video maker, ComfyUI version $($p.version) plus 29 later changes (commit $($p.commit.Substring(0, 7)), the exact copy Thicket already runs on this PC)? File: $($p.archive_file), from github.com (it may be passed on to codeload.github.com). Size: $archiveSize. It's checked against the fingerprint Thicket recorded in October before anything is unpacked, and goes to $dl, then $dir. Set up, it takes about 4.3 GB." }
    $n = 3   # Q-D1 is the archive, Q-D2 the wheels: the model files are Q-D3, Q-D4, ... in the pin's order
    foreach ($d in $cfg.Downloads) {
        $lead = 'May On-call download'
        $what = if ($d.ask) { $d.ask } else { $d.title }   # the noun comes from the pin's data, never from this script
        $free = Get-Free $models
        $freeText = if ($free -ge 0) { ", leaving {0:N1} GB free on {1}" -f (($free - $d.bytes) / 1e9), ([IO.Path]::GetPathRoot($models).TrimEnd('\')) } else { '' }
        $q += @{ Id = "Q-D$n"; Yes = $d.id; Text = "$lead ${what}? File: $($d.file), from huggingface.co ($($d.repo), version $($d.revision.Substring(0, 7))). Size: $(Format-Size $d.bytes). Goes to $(Join-Path $models $d.folder)$freeText. $($d.licence)$(if ($d.note) { ' ' + $d.note })" }
        $n++
    }
    $q
}
function Write-Questions {
    foreach ($x in (Get-Questions)) { Write-Host ''; Write-Host ("{0}  (run with: -Yes {1} -Apply)" -f $x.Id, $x.Yes); Write-Host ('  ' + $x.Text) }
    Write-Host ''
    Write-Host 'Q-D2 (only if the offline probe lists missing parts; run -Probe -Apply first): "May On-call download the {n} parts the picture and video maker still needs ({the largest three}), from pypi.org, files.pythonhosted.org and download.pytorch.org? Size: {exact total from the probe} in all. Each part is checked against a fixed list before it is installed."  (run with: -Yes wheels -Apply)'
}

# ---- dry run / plan ----
Write-Log ("comfyui-install: pin {0} (commit {1}), root {2}, {3}" -f $p.version, $p.folder, $root, $(if ($script:Dry) { 'DRY RUN (nothing is written, downloaded or run; -Apply to act)' } else { 'APPLY' }))
$uvExe = Find-Uv
$script:UvExe = $uvExe
Write-Log ("uv: " + $(if ($uvExe) { $uvExe } else { 'NOT FOUND (the install refuses without it)' }))
$existing = $null
if (Test-Path -LiteralPath $recordPath) { try { $existing = Get-Content -Raw -LiteralPath $recordPath -Encoding UTF8 | ConvertFrom-Json } catch { Refuse "$recordPath can't be read: another version or damaged; leaving it alone" } }
if ($existing -and $existing.commit -ne $p.commit) { Refuse "another version is installed here ($($existing.commit)); this script never overwrites it" }
if ((Test-Path -LiteralPath $app) -and -not $existing -and -not (Test-Path -LiteralPath (Join-Path $app 'main.py') -PathType Leaf)) { Refuse "$app exists with no install record; leaving it alone" }
Write-Log ("state: " + $(if ($existing) { "installed (record from $($existing.installed))" } elseif (Test-Path -LiteralPath $app) { 'app folder present, no record' } else { 'not installed' }))
Write-Log ("free space on the root's drive: {0:N1} GB" -f ((Get-Free $root) / 1e9))

if ($script:Dry) {
    if ($Plan -and $Apply) { Write-Log '-Plan wins over -Apply: this is a dry run, nothing is changed' }
    Write-Questions
    if ($script:Dry) {
        Write-Log ('dry run: the steps -Yes archive -Apply would take: ' + ($InstallSteps -join ' -> ') + ' (the archive is checked against its SHA-256 before it is unpacked; unpacking skips .. and reserved names; uv runs offline first with --require-hashes)')
        exit 0
    }
}

# ---- everything below changes things ----
$script:Applied = $true
Start-OpsJob -Name 'comfyui-install' -TimeLimitSec 7200   # below-normal priority, 2 h limit, held (exit 3) while a game runs
New-Item -ItemType Directory -Force $root | Out-Null
$script:LogFile = Join-Path $root 'comfyui-install.log'
Write-Log "log: $($script:LogFile)"
$yesList = @($Yes | ForEach-Object { $_.ToLowerInvariant() })
$known = @('lock', 'archive', 'wheels') + @($cfg.Downloads | ForEach-Object { $_.id })
foreach ($y in $yesList) { if ($known -notcontains $y) { Refuse "-Yes $y is not a question this script asks (lock, archive, wheels, or a download id)" } }

function Open-Checked([string]$Url, [string[]]$PinHosts, [long]$From) {
    if (Test-NetworkTestMode) { Stop-Script 2 'refused: test mode never opens a connection; tests never reach a real host' }   # second wall: before any request, whatever the root checks say
    # One GET with the redirects followed by hand: https only, at most 5 hops, every host checked, no credential, no cookies.
    for ($hop = 0; $hop -le 5; $hop++) {
        $u = [Uri]$Url
        if ($u.Scheme -ne 'https') { Refuse 'a download was sent to a non-https address' }
        Assert-HostOk $u.Host $PinHosts
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        $req = [Net.HttpWebRequest]::Create($u)
        $req.AllowAutoRedirect = $false; $req.UserAgent = 'hideout-comfyui-install'; $req.Timeout = 20000; $req.ReadWriteTimeout = 60000
        if ($From -gt 0) { $req.AddRange([long]$From) }
        try { $resp = $req.GetResponse() } catch [Net.WebException] { $resp = $_.Exception.Response; if (-not $resp) { throw } }
        $code = [int]$resp.StatusCode
        if ($code -in 301, 302, 303, 307, 308) { $loc = $resp.Headers['Location']; $resp.Close(); if (-not $loc) { throw 'redirect with no address' }; $Url = ([Uri]::new($u, $loc)).AbsoluteUri; continue }
        Write-Log ("answer {0} from {1}" -f $code, $u.Host)
        return $resp
    }
    Refuse 'more than 5 redirects'
}
function Save-Download([string]$Url, [string[]]$PinHosts, [string]$Part, [long]$MaxBytes) {
    # to a .part file; resumes with Range when one is there; stops past $MaxBytes
    if (Test-NetworkTestMode) {
        # Test mode: a fake host served by the test's own downloader script, or a refusal. Checked first, whatever the root checks say.
        $why = Get-TestNetworkRefusal $Url $ScratchTop
        if ($why) { Stop-Script 2 "refused: $why" }
        Write-Log "test mode: fake downloader for host $(([Uri]$Url).Host)"
        & $env:FOXGLOVE_TEST_DOWNLOADER -Url $Url -Part $Part
        return
    }
    $have = if (Test-Path -LiteralPath $Part) { (Get-Item -LiteralPath $Part).Length } else { 0 }
    if ($have -gt $MaxBytes) {
        # a leftover from some other file or an older pin: it can never become the right file, so it starts again
        Write-Log "the leftover partial file is larger than the pinned size ($have > $MaxBytes bytes): removed, starting again"
        Remove-Item -LiteralPath $Part -Force; $have = 0
    }
    $resp = Open-Checked $Url $PinHosts $have
    try {
        $code = [int]$resp.StatusCode
        if ($code -eq 401 -or $code -eq 403) { throw 'the host wants a sign-in for this file: unsupported, nothing downloaded' }
        if ($code -eq 416 -and $have -gt 0) { return }
        if ($code -ne 200 -and $code -ne 206) { throw "the host answered $code" }
        $mode = if ($code -eq 206) { [IO.FileMode]::Append } else { [IO.FileMode]::Create }
        $in = $resp.GetResponseStream()
        $out = New-Object IO.FileStream($Part, $mode, [IO.FileAccess]::Write)
        try {
            $buf = New-Object byte[] (1MB); $total = if ($code -eq 206) { $have } else { 0 }
            while (($n = $in.Read($buf, 0, $buf.Length)) -gt 0) {
                $out.Write($buf, 0, $n); $total += $n
                if ($total -gt $MaxBytes) { throw 'larger than the pinned size: stopped' }
            }
        } finally { $out.Dispose(); $in.Dispose() }
    } finally { $resp.Close() }
}
function Assert-Space([long]$Need, [string]$Path) {
    $free = Get-Free $Path
    if ($free -ge 0 -and $free -lt ($Need + 1GB)) { Stop-Script 5 ("not enough room on {0}: needs about {1:N1} GB, {2:N1} GB free" -f [IO.Path]::GetPathRoot($Path), ($Need / 1e9), ($free / 1e9)) }
}

# ---- step: the archive ----
function Install-Archive {
    # returns $true when it unpacked something
    Assert-RootLocked
    if ($existing -and -not $Reinstall) { Write-Log 'the archive step: already installed at this commit (use -Reinstall to unpack again)'; return $false }
    $kept = Join-Path $dir '_kept'
    if (Test-Path -LiteralPath $kept) { Refuse "$kept exists: an earlier swap did not finish and it holds the maker's own folders (.venv, user, input, output, temp). Next step: move what is in it back into $app by hand (or delete it if you know it is empty), then run this again; nothing was touched" }
    Assert-Space 6GB $root
    Assert-NoLinks $dl
    New-Item -ItemType Directory -Force $dl | Out-Null
    $zip = Join-Path $dl $p.archive_file
    $part = $zip + '.part'
    if ($ArchiveFile) {
        Write-Log "using a local copy of the archive: $ArchiveFile"
        Copy-Item -LiteralPath $ArchiveFile -Destination $part -Force
    } else {
        Write-Log "downloading $($p.archive_file) from $((Get-UrlHost $p.archive))"
        Save-Download $p.archive @($p.archive_hosts) $part 400MB
    }
    # Move first, then hash the file that is going to be opened for the unpack (no gap between the check and the use).
    Move-Item -LiteralPath $part -Destination $zip -Force
    $got = Get-Sha256 $zip
    if ($got -ne $p.archive_sha256) {
        Remove-Item -LiteralPath $zip -Force
        Stop-Script 4 ("SHA-256 mismatch for the archive (want {0}..., got {1}...): deleted, nothing was unpacked or kept" -f $p.archive_sha256.Substring(0, 8), $got.Substring(0, 8))
    }
    Write-Log ("archive checked: {0} bytes, SHA-256 matches the pin" -f (Get-Item -LiteralPath $zip).Length)
    Expand-Guarded $zip (Join-Path $dir 'app.new')
    New-Item -ItemType Directory -Force $dir | Out-Null
    # Everything that could refuse is checked BEFORE the first move, so a refusal never leaves the folders half-swapped.
    Assert-NoLinks $app @($inst.runtime_dirs)
    if (Test-Path -LiteralPath $app) {
        New-Item -ItemType Directory $kept | Out-Null
        foreach ($n in @($inst.runtime_dirs)) { if (Test-Path -LiteralPath (Join-Path $app $n)) { Move-Item -LiteralPath (Join-Path $app $n) -Destination (Join-Path $kept $n) } }
        Remove-Tree $app
    }
    Move-Item -LiteralPath (Join-Path $dir 'app.new') -Destination $app
    if (Test-Path -LiteralPath $kept) {
        # _kept is removed only when it is empty again: it is the user's own data, never deleted by recursion.
        foreach ($item in Get-ChildItem -LiteralPath $kept -Force) { $t = Join-Path $app $item.Name; Remove-Tree $t; Move-Item -LiteralPath $item.FullName -Destination $t }
        Remove-Item -LiteralPath $kept
    }
    Remove-Tree $dl
    Write-Log "unpacked to $app"
    return $true
}
function Expand-Guarded([string]$Zip, [string]$Dest) {
    # Thicket's extract(): strip the top folder, skip `..` and names Windows can't hold, never write outside Dest.
    Remove-Tree $Dest
    New-Item -ItemType Directory -Force $Dest | Out-Null
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $destFull = [IO.Path]::GetFullPath($Dest).TrimEnd('\') + '\'
    $skipped = 0
    $z = [IO.Compression.ZipFile]::OpenRead($Zip)
    try {
        foreach ($e in $z.Entries) {
            $parts = @($e.FullName.Replace('\', '/').Split('/') | Where-Object { $_ -ne '' })
            if ($parts.Count -le 1) { continue }
            $parts = $parts[1..($parts.Count - 1)]
            if ($parts -contains '..' -or $parts -contains '.') { $skipped++; continue }
            if (@($parts | Where-Object { $_ -match '[<>:"|?*\x00-\x1f]' -or $_ -match '^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\..*)?$' -or $_ -match '[. ]$' }).Count) { $skipped++; continue }
            $target = [IO.Path]::GetFullPath((Join-Path $Dest ($parts -join '\')))
            if (-not $target.StartsWith($destFull, [StringComparison]::OrdinalIgnoreCase)) { $skipped++; continue }
            if ($e.FullName.EndsWith('/')) { New-Item -ItemType Directory -Force $target | Out-Null; continue }
            New-Item -ItemType Directory -Force (Split-Path -Parent $target) | Out-Null
            [IO.Compression.ZipFileExtensions]::ExtractToFile($e, $target, $true)
        }
    } finally { $z.Dispose() }
    if ($skipped) { Write-Log "skipped $skipped entr(y/ies) that Windows can't hold or that leave the folder" }
}

# ---- step: the environment ----
function Install-Environment([bool]$Online) {
    Assert-RootLocked
    if (-not $uvExe) { Stop-Script 2 'uv is not on this PC (refusing: nothing is fetched to replace it)' }
    if (-not (Test-Path -LiteralPath (Join-Path $app 'main.py'))) { Stop-Script 2 'there is no unpacked app to set up; run -Yes archive first' }
    $v = Invoke-Uv @('--version')
    Write-Log ("uv version: " + $v.Out.Trim())
    $py = Join-Path $app '.venv\Scripts\python.exe'
    if (-not (Test-Path -LiteralPath $py)) {
        $f = Invoke-Uv @('python', 'find', '--system', $p.python, '--no-python-downloads')
        if ($f.Code -ne 0 -or -not $f.Out.Trim()) { Stop-Script 2 "no Python $($p.python) on this PC and none is downloaded: $(($f.Err).Trim())" }
        $found = ($f.Out.Trim() -split "`r?`n")[0]
        $r = Invoke-Uv @('venv', '--python', $found, '--no-python-downloads', '--quiet', (Join-Path $app '.venv'))
        if ($r.Code -ne 0) { Stop-Script 5 "uv venv failed: $(($r.Err).Trim())" }
    }
    $uvArgs = @('pip', 'install', '--python', $py)
    if (-not $Online) { $uvArgs += '--offline' }
    # The lock is checked again right before uv reads it (it was hashed at the start; this closes the gap).
    if ((Get-LockHash $LockFile) -ne $p.lock_sha256) { Refuse 'the lock changed while the script ran (SHA-256 differs from the pin)' }
    $uvArgs += @('--quiet', '--require-hashes', '--only-binary', ':all:', '-r', $LockFile, '--extra-index-url', $p.torch_index, '--index-strategy', 'unsafe-best-match')
    $r = Invoke-Uv $uvArgs
    if ($r.Code -ne 0) {
        $tail = (($r.Err + $r.Out) -split "`r?`n" | Where-Object { $_.Trim() } | Select-Object -Last 8) -join ' | '
        if (-not $Online) { Stop-Script 5 "the offline install is missing parts the uv cache lacks (needs Q-D2, then -Yes wheels): $tail" }
        Stop-Script 5 "uv pip install failed: $tail"
    }
}
function Write-Probe {
    # uv's cache against the lock, offline: which parts are missing. A scratch environment under the root, removed after.
    if (-not $uvExe) { Stop-Script 2 'uv is not on this PC' }
    $scratch = Join-Path $root '_plan'
    Remove-Tree $scratch
    New-Item -ItemType Directory -Force $scratch | Out-Null
    try {
        $f = Invoke-Uv @('python', 'find', '--system', $p.python, '--no-python-downloads')
        if ($f.Code -ne 0 -or -not $f.Out.Trim()) { Stop-Script 2 'no Python found (none is downloaded)' }
        $found = ($f.Out.Trim() -split "`r?`n")[0]
        $venv = Join-Path $scratch 'venv'
        $r = Invoke-Uv @('venv', '--python', $found, '--no-python-downloads', '--quiet', $venv)
        if ($r.Code -ne 0) { Stop-Script 5 "scratch venv failed: $(($r.Err).Trim())" }
        $r = Invoke-Uv @('pip', 'install', '--python', (Join-Path $venv 'Scripts\python.exe'), '--offline', '--dry-run', '--require-hashes', '--only-binary', ':all:', '-r', $LockFile, '--extra-index-url', $p.torch_index, '--index-strategy', 'unsafe-best-match')
        $text = ($r.Err + "`n" + $r.Out).Trim()
        Write-Log ("probe exit code {0}: {1}" -f $r.Code, $(if ($r.Code -eq 0) { 'the cache holds every locked part (no Q-D2 needed)' } else { 'the cache lacks parts: Q-D2 is needed (list below)' }))
        foreach ($l in ($text -split "`r?`n" | Select-Object -First 60)) { Write-Log "  uv: $l" }
    } finally { Remove-Tree $scratch }
}

# ---- step: the files beside the app, and the record ----
function Write-Beside {
    New-Item -ItemType Directory -Force (Join-Path $dir '.') | Out-Null
    foreach ($n in 'input', 'output', 'temp', 'user', 'custom_nodes') { New-Item -ItemType Directory -Force (Join-Path $work $n) | Out-Null }
    $base = $models.Replace('\', '/')
    $yaml = "# Written by Hideout's comfyui-install.ps1 (G4a): the maker reads models from the shared model folder.`nhideout:`n    base_path: $base`n"
    foreach ($f in @($inst.model_folders)) { $yaml += "    ${f}: $f`n" }
    [IO.File]::WriteAllText((Join-Path $dir 'extra_model_paths.yaml'), $yaml, (New-Object Text.UTF8Encoding($false)))
}
function Test-RuntimePath([string]$Rel) {
    foreach ($part in $Rel.Split('/')) { foreach ($d in @($inst.runtime_dirs)) { if ($d -ieq $part) { return $true } } }
    $false
}
function Write-Record {
    $files = [ordered]@{}
    $dirFull = [IO.Path]::GetFullPath($dir).TrimEnd('\') + '\'
    $rels = New-Object 'System.Collections.Generic.List[string]'
    # A walk that never follows a link or junction and does not enter the maker's own folders (the start files are added below).
    $script:LinkSeen = $null
    foreach ($f in (Get-LinkFreeFiles $dir @($inst.runtime_dirs))) {
        $rel = $f.FullName.Substring($dirFull.Length).Replace('\', '/')
        if ($rel -eq 'install.json' -or $rel -like 'install.json.*') { continue }
        if (Test-RuntimePath $rel) { continue }
        $rels.Add($rel)
    }
    foreach ($s in @($inst.start_files)) { if (-not $rels.Contains($s)) { $rels.Add($s) } }
    foreach ($rel in ($rels | Sort-Object { $_ })) {
        $path = Join-Path $dir ($rel.Replace('/', '\'))
        $fi = Get-Item -LiteralPath $path
        $files[$rel] = [ordered]@{ size = [long]$fi.Length; mtime = [long][DateTimeOffset]::new($fi.LastWriteTimeUtc).ToUnixTimeMilliseconds(); sha256 = (Get-Sha256 $path) }
    }
    $cfgText = Get-Content -Raw -LiteralPath (Join-Path $app '.venv\pyvenv.cfg')
    $home_ = if ($cfgText -match '(?m)^home\s*=\s*(.+?)\s*$') { $Matches[1] } else { throw 'pyvenv.cfg has no home' }
    $pyver = if ($cfgText -match '(?m)^version(?:_info)?\s*=\s*(\S+)') { $Matches[1] } else { 'unknown' }
    $basePy = Join-Path $home_ 'python.exe'
    $uvv = ((Invoke-Uv @('--version')).Out.Trim() -replace '^uv\s+', '' -split '\s+')[0]
    $record = [ordered]@{
        version = 1; commit = $p.commit; folder = $p.folder; installed = (Get-Date -Format s); uv = $uvv
        python = [ordered]@{ path = $basePy; size = [long](Get-Item -LiteralPath $basePy).Length; version = $pyver }
        files = $files
    }
    $tmp = $recordPath + '.tmp'
    [IO.File]::WriteAllText($tmp, ($record | ConvertTo-Json -Depth 6), (New-Object Text.UTF8Encoding($false)))
    Move-Item -LiteralPath $tmp -Destination $recordPath -Force
    Write-Log ("install.json written: {0} files recorded" -f $files.Count)
}

# ---- step: check ----
function Test-Install {
    # The 'check' step: the record just written describes what is on the disk (the size and the SHA-256 of each file that runs first).
    $rec = Get-Content -Raw -LiteralPath $recordPath -Encoding UTF8 | ConvertFrom-Json
    foreach ($s in @($inst.start_files)) {
        $prop = $rec.files.PSObject.Properties[$s]
        if (-not $prop) { Stop-Script 5 "check: start file $s is not in the record" }
        $path = Join-Path $dir ($s.Replace('/', [string][char]92))
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { Stop-Script 5 "check: start file $s is missing" }
        if ((Get-Item -LiteralPath $path).Length -ne $prop.Value.size -or (Get-Sha256 $path) -ne $prop.Value.sha256) { Stop-Script 5 "check: start file $s does not match the record" }
    }
    Write-Log 'check: the record matches the files that run first'
}

# ---- step: one model file ----
function Install-Model($d) {
    $destDir = Join-Path $models $d.folder
    $final = Join-Path $destDir $d.file
    if (Test-Path -LiteralPath $final) {
        if ((Get-Item -LiteralPath $final).Length -eq $d.bytes -and (Get-Sha256 $final) -eq $d.sha256) { Write-Log "$($d.file) is already on this PC, checked"; return }
        Refuse "$final exists and is a different file; never overwritten"
    }
    Assert-Space $d.bytes $models
    New-Item -ItemType Directory -Force $destDir | Out-Null
    $part = $final + '.part'
    Write-Log "downloading $($d.file) ($(Format-Size $d.bytes)) from huggingface.co"
    Save-Download $d.url @($downloadHosts) $part $d.bytes
    if ((Get-Item -LiteralPath $part).Length -ne $d.bytes) { Stop-Script 5 "$($d.file): the download stopped short; the .part is kept, run it again to carry on" }
    $got = Get-Sha256 $part
    if ($got -ne $d.sha256) {
        Remove-Item -LiteralPath $part -Force
        Stop-Script 4 ("SHA-256 mismatch for $($d.file) (want {0}..., got {1}...): deleted, nothing was kept" -f $d.sha256.Substring(0, 8), $got.Substring(0, 8))
    }
    Move-Item -LiteralPath $part -Destination $final
    $rows = @()
    if (Test-Path -LiteralPath $ModelRecord) { try { $rows = @(Get-Content -Raw -LiteralPath $ModelRecord -Encoding UTF8 | ConvertFrom-Json) } catch { Write-Log "model record unreadable; not changed: $ModelRecord"; return } }
    $rows += [pscustomobject][ordered]@{ repo = $d.repo; revision = $d.revision; file = $d.path; bytes = [long]$d.bytes; sha256 = $d.sha256; destination = $final }
    New-Item -ItemType Directory -Force (Split-Path -Parent $ModelRecord) | Out-Null
    [IO.File]::WriteAllText($ModelRecord + '.tmp', (ConvertTo-Json -InputObject @($rows) -Depth 4), (New-Object Text.UTF8Encoding($false)))
    Move-Item -LiteralPath ($ModelRecord + '.tmp') -Destination $ModelRecord -Force
    Write-Log "$($d.file) downloaded, checked and recorded"
}

# ---- run ----
if ($Probe) { Write-Probe; Stop-Script 0 'probe done' }
$ranSomething = $false
$unpacked = $false
if ($yesList -contains 'lock') { Lock-Root; $ranSomething = $true }
if ($yesList -contains 'archive') { $unpacked = [bool](Install-Archive); $ranSomething = $true }
$needEnv = $unpacked -or ($yesList -contains 'wheels') -or ((Test-Path -LiteralPath (Join-Path $app 'main.py')) -and -not (Test-Path -LiteralPath $recordPath))
if ($needEnv -and (Test-Path -LiteralPath (Join-Path $app 'main.py'))) {
    Install-Environment ($yesList -contains 'wheels')
    Write-Beside
    Write-Record
    Test-Install
    $ranSomething = $true
}
foreach ($d in $cfg.Downloads) { if ($yesList -contains $d.id) { Install-Model $d; $ranSomething = $true } }
if (-not $ranSomething) { Stop-Script 0 'nothing asked for: give -Yes lock, -Yes archive, -Yes wheels or a download id after the user''s yes (see the questions above)' }
Stop-Script 0 'done'
