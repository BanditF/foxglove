# MIT. Asks the installed hub whether Gaming mode is on (#1832): `hideout.exe --gaming` (contract 1.41:
# exit 3 = on, 0 = off, anything else = can't tell; 1.50 adds exit 6 = unknown, Hideout is still checking for games or can't: not on, not off). Dot-source it after ops-common.ps1 (it uses Invoke-Bounded,
# which starts the child with no console window). Never launches a Hideout window:
#   - the exe is run only if its file name is hideout.exe (a test's stub says so with LQ_ALLOW_ANY_HIDEOUT_EXE=1)
#     and its bytes contain "--gaming": an older hideout.exe handed that word would start Hideout or raise its
#     window, so it is never run;
#   - a build that carries the word also carries the handler, which runs before any window or single-instance code.

# True only if the file's bytes contain "--gaming". Read-only; never runs the exe.
function Test-ExeHasGamingFlag([string]$Path) {
    if (-not $Path -or -not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $false }
    $buf = New-Object byte[] 1048576
    $keep = '--gaming'.Length - 1
    try { $fs = [IO.File]::Open($Path, 'Open', 'Read', 'ReadWrite') } catch { return $false }
    try {
        $have = 0
        while (($n = $fs.Read($buf, $have, $buf.Length - $have)) -gt 0) {
            $total = $have + $n
            if ([Text.Encoding]::GetEncoding(28591).GetString($buf, 0, $total).Contains('--gaming')) { return $true }
            $have = [Math]::Min($keep, $total)
            [Array]::Copy($buf, $total - $have, $buf, 0, $have)
        }
    } finally { $fs.Dispose() }
    $false
}

# Test overrides are default-deny (#1832): -HideoutExe / env FOXGLOVE_HIDEOUT_EXE and LQ_ALLOW_ANY_HIDEOUT_EXE are honoured only under
# FOXGLOVE_TEST_MODE (any non-empty value, as test-guard.ps1) or when -Hooked (game-check's own test hooks are set); otherwise they
# are ignored with one line. The path must be rooted (a bare name would be searched for on PATH and in the current folder).
function Test-HubOverrideAllowed([bool]$Hooked) { $Hooked -or -not [string]::IsNullOrEmpty($env:FOXGLOVE_TEST_MODE) }

function Resolve-HubExePath([string]$Explicit, [bool]$Hooked) {
    $installed = if ($env:LOCALAPPDATA -and -not $Hooked) { Join-Path $env:LOCALAPPDATA 'Programs\Hideout\hideout.exe' } else { $null }
    $want = if ($Explicit) { $Explicit } else { $env:FOXGLOVE_HIDEOUT_EXE }
    if (-not $want) { return $installed }
    if (-not (Test-HubOverrideAllowed $Hooked)) { Write-Host 'game-check: ignoring the hideout.exe override (it is honoured only under FOXGLOVE_TEST_MODE)'; return $installed }
    if (-not [IO.Path]::IsPathRooted($want)) { Write-Host 'game-check: ignoring the hideout.exe override (it must be a full path)'; return $installed }
    $want
}

# The hub's answer in full: @{ State = 'on' | 'off' | 'unknown'; Text; Hint; Said }.
#   State: 'on' is exit 3 only (the toggle or a game; after #1994 the keyboard game layer never holds), 'off' is exit 0,
#   anything else (another code, a timeout, no usable exe, an error starting it) is 'unknown'. Exit 6 (`unknown (Hideout is still checking for games...)`)
#   is 'unknown' too, never a hold and never off; Said is $true then, so a caller can say that the hub could not tell.
#   Text: the first line the exe printed, e.g. `on (Escape from Tarkov is running)`; '' when it printed nothing.
#   Hint: $true when the line says the keyboard game layer is on while nothing is held
#   (`off (keyboard game layer is on; it pauses nothing)`, exit 0): that is State 'off', never a hold.
function Get-HubGamingReply([string]$Exe, [int]$TimeoutSec = 3, [bool]$Hooked = $false) {
    $none = @{ State = 'unknown'; Text = ''; Hint = $false; Said = $false }
    if (-not $Exe -or -not [IO.Path]::IsPathRooted($Exe)) { return $none }
    $leaf = Split-Path -Leaf $Exe
    $anyName = ($env:LQ_ALLOW_ANY_HIDEOUT_EXE -eq '1' -and (Test-HubOverrideAllowed $Hooked))
    if ($leaf -ne 'hideout.exe' -and -not $anyName) { return $none }
    if (-not (Test-ExeHasGamingFlag $Exe)) { return $none }
    try { $r = Invoke-Bounded -File $Exe -Arguments @('--gaming') -TimeoutSec $TimeoutSec } catch { return $none }
    $text = (([string]$r.Out -split "`r?`n" | Where-Object { $_.Trim() } | Select-Object -First 1) + '').Trim()
    $state = switch ($r.Code) { 3 { 'on' } 0 { 'off' } default { 'unknown' } }
    @{ State = $state; Text = $text; Hint = ($state -eq 'off' -and $text -match 'keyboard game layer'); Said = ($r.Code -eq 6) }
}

# 'on' (exit 3), 'off' (exit 0) or 'unknown' (exit 6 or any other code, a timeout, no usable exe, an error starting it).
function Get-HubGamingState([string]$Exe, [int]$TimeoutSec = 3, [bool]$Hooked = $false) {
    (Get-HubGamingReply $Exe $TimeoutSec $Hooked).State
}
