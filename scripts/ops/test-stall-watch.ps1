# MIT. Window-free tests for scripts/ops/stall-watch.ps1 and the Task Scheduler launcher text: fake
# status files in a temp folder. Nothing real is launched, registered or changed.
#   powershell -File scripts\ops\test-stall-watch.ps1
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$fails = 0
function Check([string]$name, $cond) { if ($cond) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:fails++ } }
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("stall-watch-test-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $tmp | Out-Null
$ps = (Get-Command powershell).Source
$s = Join-Path $here 'stall-watch.ps1'
$status = Join-Path $tmp 'stall-status.json'
function Run { & $ps -NoProfile -ExecutionPolicy Bypass -File $s -ToolsDir $tmp -MaxHours 0.0001 -RecheckSec 1 2>&1 | Out-String }
function Alarm([string]$line) { Set-Content $status "{`"action`":`"alarm`",`"alarm`":{`"lines`":[`"$line`"]},`"last_check`":`"t1`"}" -Encoding UTF8 }
$watch = $null
try {
    . $s
    $now = Get-Date
    Check 'new: none is quiet' ($null -eq (Get-NewAlarm ([pscustomobject]@{ action = 'none' }) $null $now))
    $st = [pscustomobject]@{ action = 'alarm'; alarm = [pscustomobject]@{ lines = @('a: nothing for 120 min', 'e: C: has 40 GB free') } }
    $a = Get-NewAlarm $st $null $now
    Check 'new: an alarm carries every line and what the Hub does' ($a.message.StartsWith("Stall check:`na: nothing for 120 min`ne: C: has 40 GB free`n") -and $a.message -match 'push notification')
    $seen = [pscustomobject]@{ at = $now.AddHours(-1).ToString('o'); key = $a.key }
    $st.alarm.lines = @('a: nothing for 180 min', 'e: C: has 39 GB free')
    Check 'new: the same alarm with new counts is quiet' ($null -eq (Get-NewAlarm $st $seen $now))
    Check 'new: it returns after 6 h' ($null -ne (Get-NewAlarm $st $seen $now.AddHours(6)))
    $st.alarm.lines = @('g: stopped on a usage limit: session abc')
    Check 'new: a different alarm is not held back' ($null -ne (Get-NewAlarm $st $seen $now))
    $f = [pscustomobject]@{ action = 'freeze_lifted'; last_check = 't2' }
    $fa = Get-NewAlarm $f $null $now
    Check 'new: freeze_lifted once per check' ($fa.message -match 'freeze lifted' -and $null -eq (Get-NewAlarm $f ([pscustomobject]@{ at = $now.ToString('o'); key = $fa.key }) $now))

    $o = Run
    Check 'watch: no status file -> times out and asks to re-arm' ($LASTEXITCODE -eq 0 -and $o -match 'nothing new' -and $o -match 're-arm' -and $o -match 'never')
    Alarm 'a: 120 min'
    $o = Run
    Check 'watch: an alarm already there is printed and recorded' ($o -match 'a: 120 min' -and $o -match 're-arm' -and (Get-Content -Raw (Join-Path $tmp 'stall-seen.json')) -match 'a: 120 min')
    $o = Run
    Check 'watch: a seen alarm is not printed again' ($o -match 'nothing new')
    Set-Content $status 'half a fi' -Encoding UTF8
    $o = Run
    Check 'watch: a broken status file is survived' ($LASTEXITCODE -eq 0 -and $o -match 'nothing new')

    # Written while the watch waits: the watch ends on its own and prints it.
    Remove-Item $status
    $out = Join-Path $tmp 'out.txt'
    $watch = Start-Process $ps -PassThru -WindowStyle Hidden -RedirectStandardOutput $out -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$s`"", '-ToolsDir', "`"$tmp`"", '-MaxHours', '0.02', '-RecheckSec', '2'
    Start-Sleep -Seconds 3
    $waiting = -not $watch.HasExited
    Alarm 'g: stopped on a usage limit: session xyz'
    $ended = $watch.WaitForExit(30000)
    if (-not $ended) { $watch.Kill() }
    Check 'watch: waits, then wakes on a new alarm' ($waiting -and $ended -and (Get-Content -Raw $out) -match 'session xyz')

    # Launcher text: register -WhatIf changes nothing and the script parses.
    $r = Join-Path $here 'register-stall-check.ps1'
    $err = $null; [void][System.Management.Automation.Language.Parser]::ParseFile($r, [ref]$null, [ref]$err)
    Check 'register script parses' (-not $err)
    $w = & $ps -NoProfile -ExecutionPolicy Bypass -File $r -WhatIf 2>&1 | Out-String
    Check 'register -WhatIf names the launcher' ($w -match 'would write .*stall-check-hidden\.vbs')
}
finally {
    # A watch still running holds files in $tmp.
    if ($watch -and -not $watch.HasExited) { $watch.Kill(); $null = $watch.WaitForExit(5000) }
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($fails) { Write-Host "$fails FAILED"; exit 1 }
Write-Host 'all passed'
