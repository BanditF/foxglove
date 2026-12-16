# MIT. Shared helpers for the scripts in scripts/ops (#949). Dot-source it.
# Every ops script: hard time limit (a watchdog child, no window), below-normal priority, exits
# early with 3 while a game runs, never launches a GUI, writes ONE summary line.

function Get-OpsDir {
    $d = if ($env:FOXGLOVE_OPS_DIR) { $env:FOXGLOVE_OPS_DIR } else { Join-Path $env:LOCALAPPDATA 'Foxglove\ops' }
    if (-not (Test-Path $d)) { New-Item -ItemType Directory -Force $d | Out-Null }
    $d
}

$script:OpsWatchdog = $null
$script:OpsName = 'ops'

function Start-OpsJob {
    param([Parameter(Mandatory)][string]$Name, [int]$TimeLimitSec = 600, [switch]$SkipGameCheck)
    $script:OpsName = $Name
    try { (Get-Process -Id $PID).PriorityClass = 'BelowNormal' } catch {}
    if ($TimeLimitSec -gt 0) {
        # A separate hidden process ends this one if it overruns, even inside a native call, and
        # says so in summary.log (the killed job cannot), trying a few times if the file is held.
        # The path and name go by environment variable, so no character in them (PowerShell also reads
        # typographic apostrophes as quotes) can break the command. No double quotes inside $cmd.
        $env:FOXGLOVE_OPS_KILL_LOG = Join-Path (Get-OpsDir) 'summary.log'
        $env:FOXGLOVE_OPS_KILL_NAME = $Name
        $cmd ="`$p = Get-Process -Id $PID -ErrorAction SilentlyContinue; if (-not `$p) { exit }; " +
               "Wait-Process -InputObject `$p -Timeout $TimeLimitSec -ErrorAction SilentlyContinue; " +
               "if (`$p.HasExited) { exit }; `$ran = [int]((Get-Date) - `$p.StartTime).TotalSeconds; " +
               "try { Stop-Process -InputObject `$p -Force -ErrorAction Stop } catch { exit }; " +
               "`$line = '{0} {1} killed: over the $TimeLimitSec s time limit, stopped after {2} s' -f (Get-Date -Format s), `$env:FOXGLOVE_OPS_KILL_NAME, `$ran; " +
               "foreach (`$try in 1..5) { try { Add-Content -Encoding UTF8 -LiteralPath `$env:FOXGLOVE_OPS_KILL_LOG -Value `$line -ErrorAction Stop; break } catch { Start-Sleep -Seconds 1 } }"
        $script:OpsWatchdog = Start-Hidden -File 'powershell.exe' -Arguments '-NoProfile', '-NonInteractive', '-Command', $cmd
        Remove-Item Env:FOXGLOVE_OPS_KILL_LOG, Env:FOXGLOVE_OPS_KILL_NAME -ErrorAction SilentlyContinue
    }
    if (-not $SkipGameCheck) {
        # -Reason: the one line `held: game running (...)` or `busy: GPU 62%` (#1994), so the summary says which.
        $gcLine = @(& (Join-Path $PSScriptRoot 'game-check.ps1') -Quiet -Reason) | Where-Object { $_ -is [string] } | Select-Object -First 1
        if ($LASTEXITCODE -eq 3) {
            $gcText = if ($gcLine -match '^busy: (.+)$') { "PC busy ($($Matches[1])), not a game" } else { 'game running' }
            Stop-OpsJob -Status 'skipped' -Text $gcText -Code 3
        }
    }
}

# The one summary line, to stdout and to ops\summary.log. Ends the process with $Code.
function Stop-OpsJob {
    param([string]$Status = 'ok', [string]$Text = '', [int]$Code = 0)
    $line = '{0} {1} {2}: {3}' -f (Get-Date -Format s), $script:OpsName, $Status, $Text
    # A games list the game check could not use (game-check.ps1 leaves one line): said here, where every caller prints.
    try { $nf = Join-Path (Get-OpsDir) 'game-check-note.txt'; if (Test-Path -LiteralPath $nf) { $nt = ((Get-Content -Raw -LiteralPath $nf) -replace '\s+', ' ').Trim(); if ($nt) { $line += " [game list: $nt]" } } } catch {}
    Write-Host $line
    try { Add-Content -Encoding UTF8 -Path (Join-Path (Get-OpsDir) 'summary.log') -Value $line } catch {}
    if ($script:OpsWatchdog) { try { Stop-Process -Id $script:OpsWatchdog.Id -Force -ErrorAction SilentlyContinue } catch {} }
    exit $Code
}

# One command-line argument, quoted the way CommandLineToArgvW reads it back.
function ConvertTo-ArgText([string]$Arg) {
    if ($Arg -ne '' -and $Arg -notmatch '[\s"]') { return $Arg }
    '"' + ($Arg -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}

# Starts a program with NO console window and no focus grab (CreateNoWindow, no shell): the way every script
# and test here starts a console child, so a gate or service that has no console of its own never pops a
# terminal window per child. -Capture redirects stdout/stderr (read them from .OutTask / .ErrTask after exit);
# without it the child inherits ours. Returns the Process. A .cmd/.bat runs through cmd.exe, also windowless.
function Start-Hidden {
    param([Parameter(Mandatory)][string]$File, [string[]]$Arguments = @(), [string]$WorkDir, [switch]$Capture)
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $File
    $psi.Arguments = ($Arguments | ForEach-Object { ConvertTo-ArgText ([string]$_) }) -join ' '
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    if ($WorkDir) { $psi.WorkingDirectory = $WorkDir }
    if ($Capture) {
        $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true
        $psi.StandardOutputEncoding = [Text.Encoding]::UTF8; $psi.StandardErrorEncoding = [Text.Encoding]::UTF8
    }
    $p = [System.Diagnostics.Process]::Start($psi)
    if ($Capture) {
        $p | Add-Member -NotePropertyName OutTask -NotePropertyValue $p.StandardOutput.ReadToEndAsync()
        $p | Add-Member -NotePropertyName ErrTask -NotePropertyValue $p.StandardError.ReadToEndAsync()
    }
    $p
}

# Runs an external command with a hard wait, windowless; returns @{Code; Out; Err}. Code -1 on timeout (killed).
function Invoke-Bounded {
    param([Parameter(Mandatory)][string]$File, [string[]]$Arguments = @(), [int]$TimeoutSec = 60, [string]$WorkDir)
    $p = Start-Hidden -File $File -Arguments $Arguments -WorkDir $WorkDir -Capture
    if (-not $p.WaitForExit($TimeoutSec * 1000)) { try { $p.Kill() } catch {}; return @{ Code = -1; Out = ''; Err = 'timeout' } }
    $p.WaitForExit()
    # a grandchild that kept our pipe open must not hold the read past the time limit
    $o = if ($p.OutTask.Wait(5000)) { $p.OutTask.Result } else { '' }
    $e = if ($p.ErrTask.Wait(5000)) { $p.ErrTask.Result } else { '' }
    @{ Code = $p.ExitCode; Out = $o; Err = $e }
}

# For tests: Invoke-Bounded, but the way a native call reads: returns stdout then stderr as one string and sets
# $LASTEXITCODE. Child output is captured, never shown; a timeout (default 10 min) returns 'timeout', code -1.
function Invoke-HiddenText {
    param([Parameter(Mandatory)][string]$File, [string[]]$Arguments = @(), [int]$TimeoutSec = 600)
    $r = Invoke-Bounded -File $File -Arguments $Arguments -TimeoutSec $TimeoutSec
    $global:LASTEXITCODE = $r.Code
    [string]$r.Out + [string]$r.Err
}
