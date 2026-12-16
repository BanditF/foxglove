# MIT. Asks the installed hub whether Gaming mode is on (#1832): `hideout.exe --gaming` (contract 1.41:
# exit 3 = on, 0 = off, anything else = can't tell). Dot-source it after ops-common.ps1 (it uses Invoke-Bounded,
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

# 'on' (exit 3), 'off' (exit 0) or 'unknown' (any other code, a timeout, no usable exe, an error starting it).
function Get-HubGamingState([string]$Exe, [int]$TimeoutSec = 3) {
    if (-not $Exe) { return 'unknown' }
    $leaf = Split-Path -Leaf $Exe
    if ($leaf -ne 'hideout.exe' -and $env:LQ_ALLOW_ANY_HIDEOUT_EXE -ne '1') { return 'unknown' }
    if (-not (Test-ExeHasGamingFlag $Exe)) { return 'unknown' }
    try { $r = Invoke-Bounded -File $Exe -Arguments @('--gaming') -TimeoutSec $TimeoutSec } catch { return 'unknown' }
    switch ($r.Code) { 3 { 'on' } 0 { 'off' } default { 'unknown' } }
}
