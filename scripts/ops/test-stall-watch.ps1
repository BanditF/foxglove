# MIT. Window-free tests for scripts/ops/stall-watch.ps1 and the Task Scheduler launcher text: fake
# status files in a temp folder. Nothing real is launched, registered or changed.
#   powershell -File scripts\ops\test-stall-watch.ps1
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
. (Join-Path $here 'ops-common.ps1')   # Invoke-HiddenText / Start-Hidden: every child below runs with no console window
$fails = 0
function Check([string]$name, $cond) { if ($cond) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:fails++ } }
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("stall-watch-test-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $tmp | Out-Null
$ps = (Get-Command powershell).Source
$s = Join-Path $here 'stall-watch.ps1'
$status = Join-Path $tmp 'stall-status.json'
function Run([string[]]$More = @()) { Invoke-HiddenText $ps (@('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $s, '-ToolsDir', $tmp, '-MaxHours', '0.0001', '-RecheckSec', '1') + $More) }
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
        $watch = Start-Hidden -File $ps -Capture -Arguments '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $s, '-ToolsDir', $tmp, '-MaxHours', '0.02', '-RecheckSec', '2'
    Start-Sleep -Seconds 3
    $waiting = -not $watch.HasExited
    Alarm 'g: stopped on a usage limit: session xyz'
    $ended = $watch.WaitForExit(30000)
    if (-not $ended) { $watch.Kill() }
    Check 'watch: waits, then wakes on a new alarm' ($waiting -and $ended -and $watch.OutTask.Result -match 'session xyz')

    # A dead check: only awake time without a new last_check counts.
    $t = [datetime]'2026-11-20T08:00:00'
    function Ticks($kept, $check, [datetime]$from, [int]$minutes) {
        for ($m = 0; $m -le $minutes; $m += 5) { $kept = Update-AwakeState $kept $check $from.AddMinutes($m) 660 }
        $kept
    }
    $k = Ticks $null 'c1' $t 145
    Check 'stale: 145 min awake is quiet' ($k.awake_sec -eq 145 * 60 -and $null -eq (Get-StaleAlarm $k $t.AddMinutes(145)))
    $k = Ticks $k 'c1' $t.AddMinutes(150) 0
    $msg = Get-StaleAlarm $k $t.AddMinutes(150)
    Check 'stale: 150 min awake alarms, naming the last check' ($msg.StartsWith("Stall check:`nh: ") -and $msg -match 'last check c1, 150 min awake' -and $msg -match 'push notification')
    $k.alarmed_at = $t.AddMinutes(150).ToString('o')
    $k = Ticks $k 'c1' $t.AddMinutes(155) 350
    Check 'stale: not said again within 6 h' ($null -eq (Get-StaleAlarm $k $t.AddMinutes(505)))
    $k = Ticks $k 'c1' $t.AddMinutes(510) 0
    Check 'stale: said again after 6 h' ($null -ne (Get-StaleAlarm $k $t.AddMinutes(510)))
    $back = $t.AddDays(-30)   # the clock set back after an alarm: alarmed_at is now in the future
    $b = Update-AwakeState $k 'c1' $back 660
    Check 'stale: a clock set back is quiet until settled' ($b.awake_sec -eq $k.awake_sec -and $null -eq (Get-StaleAlarm $b $back))
    $b = Ticks $b 'c1' $back 15
    Check 'stale: a clock set back does not mute the repeat' ($null -ne (Get-StaleAlarm $b $back.AddMinutes(15)))
    $k = Update-AwakeState $k 'c2' $t.AddMinutes(515) 660
    Check 'stale: a new check starts the count again' ($k.awake_sec -eq 0 -and -not $k.alarmed_at)
    $k = Ticks $null 'c1' $t 60
    $woke = $t.AddHours(10)
    $k = Update-AwakeState $k 'c1' $woke 660
    Check 'stale: time asleep adds nothing' ($k.awake_sec -eq 3600 -and $null -eq (Get-StaleAlarm $k $woke))
    $k = Ticks $null 'c1' $t 140
    $k = Ticks $k 'c1' $woke 10
    Check 'stale: a fresh wake is quiet even past the count' ($k.awake_sec -eq 150 * 60 -and $null -eq (Get-StaleAlarm $k $woke.AddMinutes(10)))
    $k = Ticks $k 'c1' $woke.AddMinutes(15) 0
    Check 'stale: it alarms once settled after the wake' ($null -ne (Get-StaleAlarm $k $woke.AddMinutes(15)))
    $k = Ticks $null 'c1' $woke 0
    Check 'stale: a first watch starts from nothing' ($k.awake_sec -eq 0)

    # The watch itself, with a seeded record (as a re-arm finds it).
    $awakeFile = Join-Path $tmp 'stall-awake.json'
    function Seed($check, $awakeMin, $tickAgoMin) {
        $n = Get-Date
        [ordered]@{ last_check = $check; awake_sec = $awakeMin * 60; awake_since = $n.AddMinutes(-60).ToString('o'); tick = $n.AddMinutes(-$tickAgoMin).ToString('o'); alarmed_at = $null } | ConvertTo-Json | Set-Content $awakeFile -Encoding UTF8
    }
    $old = (Get-Date).AddHours(-5).ToString('o')
    Set-Content $status "{`"action`":`"none`",`"last_check`":`"$old`"}" -Encoding UTF8
    Remove-Item (Join-Path $tmp 'stall-seen.json') -ErrorAction SilentlyContinue
    Seed $old 200 1
    $o = Run -More '-MaxGapSec', '600'
    Check 'watch: a dead check is printed with the re-arm line' ($LASTEXITCODE -eq 0 -and $o -match 'h: the check itself has stopped' -and $o -match 're-arm')
    $o = Run -More '-MaxGapSec', '600'
    Check 'watch: the dead check is not printed again after a re-arm' ($o -match 'nothing new' -and $o -notmatch 'h: the check')
    Check 'watch: the dead check leaves stall-seen.json alone' (-not (Test-Path (Join-Path $tmp 'stall-seen.json')))
    Seed $old 100 600
    $o = Run -More '-MaxGapSec', '600'
    Check 'watch: an old status after a long gap is quiet' ($o -match 'nothing new')
    Seed 'before' 200 1
    $o = Run -More '-MaxGapSec', '600'
    Check 'watch: a newer check is quiet' ($o -match 'nothing new' -and (Get-Content -Raw $awakeFile | ConvertFrom-Json).awake_sec -lt 60)
    Seed $old 200 1
    Set-Content $status 'half a fi' -Encoding UTF8
    $o = Run -More '-MaxGapSec', '600'
    Check 'watch: an unreadable status keeps the count' ($o -match 'h: the check itself')
    Remove-Item $awakeFile, $status -ErrorAction SilentlyContinue
    # While it waits: its own wake-ups add up and end it (no status was ever written).
    $o = Invoke-HiddenText $ps @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $s, '-ToolsDir', $tmp, '-MaxHours', '0.01', '-RecheckSec', '1', '-MaxGapSec', '30', '-StaleMin', '0.05', '-SettleMin', '0.05')
    Check 'watch: awake time adds up while it waits' ($o -match 'h: the check itself has stopped: last check never')
    Remove-Item $awakeFile -ErrorAction SilentlyContinue

    # Launcher text: register -WhatIf changes nothing and the script parses.
    $r = Join-Path $here 'register-stall-check.ps1'
    $err = $null; [void][System.Management.Automation.Language.Parser]::ParseFile($r, [ref]$null, [ref]$err)
    Check 'register script parses' (-not $err)
    $w = Invoke-HiddenText $ps @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $r, '-WhatIf')
    Check 'register -WhatIf names the launcher' ($w -match 'would write .*stall-check-hidden\.vbs')
}
finally {
    # A watch still running holds files in $tmp.
    if ($watch -and -not $watch.HasExited) { $watch.Kill(); $null = $watch.WaitForExit(5000) }
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($fails) { Write-Host "$fails FAILED"; exit 1 }
Write-Host 'all passed'
