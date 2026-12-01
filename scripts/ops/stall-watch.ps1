# MIT. The Hub's end of the stall check. The Hub runs this as a background command; it waits on
# stall-status.json (written hourly by stall-check.ps1 from Task Scheduler, no model involved),
# prints the first new alarm or freeze_lifted and exits, which wakes the Hub. The Hub then re-arms it.
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\ops\stall-watch.ps1 [-MaxHours 12]
# A waiting watch costs no Claude tokens. It ends by itself after -MaxHours (also a wake, to re-arm).
# stall-seen.json records the last alarm printed; the same alarm (ignoring minute and GB counts) is
# not printed again for 6 h. Not a cross-session message: the app holds one from a sender in another
# permission mode, and a headless sender gets no approval (tested 11/30).
# It also alarms when the check itself looks dead: -StaleMin of awake time with no new last_check.
# Awake time is added up between the watch's own wake-ups and kept in stall-awake.json across
# re-arms; a gap over -MaxGapSec (the PC slept, or no watch ran) adds nothing, and after such a gap
# it stays quiet for -SettleMin so the check can catch up.
param(
    [string]$ToolsDir,          # default: <Root>\worktrees\_tools
    [double]$MaxHours = 12,
    [int]$RecheckSec = 300,     # a missed file event is picked up after this long
    [double]$StaleMin = 150,    # awake minutes without a new check before the check counts as dead
    [double]$SettleMin = 15,    # unbroken awake minutes needed too (a fresh wake is quiet)
    [int]$MaxGapSec = 0         # a longer gap between wake-ups is not awake time; 0: 2 x RecheckSec + 60
)
$ErrorActionPreference = 'Stop'

# Pure: the stall status and what was last seen in; @{ message; key } out, or $null when nothing is new.
function Get-NewAlarm($Status, $Seen, [datetime]$Now) {
    switch ($Status.action) {
        'alarm' {
            $lines = @($Status.alarm.lines)
            $message = "Stall check:`n" + ($lines -join "`n") + "`nHub: fix it now (a usage limit: switch that session or agent to another model). If you cannot, send the user one push notification."
            $key = ($lines -join "`n") -replace '\d+ (min|GB)', 'N $1'
        }
        'freeze_lifted' {
            $message = 'Stall check: game over, freeze lifted. Resume Planner and On-call.'
            $key = "freeze_lifted $($Status.last_check)"
        }
        default { return $null }
    }
    if ($Seen -and $Seen.key -eq $key -and ($Now - [datetime]$Seen.at).TotalHours -lt 6) { return $null }
    @{ message = $message; key = $key }
}

# Pure: the kept awake record (or $null) and the status's last_check in; the new record out.
function Update-AwakeState($Kept, [string]$LastCheck, [datetime]$Now, [double]$MaxGapSec) {
    $new = [ordered]@{ last_check = $LastCheck; awake_sec = 0.0; awake_since = $Now.ToString('o'); tick = $Now.ToString('o'); alarmed_at = $null }
    if (-not $Kept -or -not $Kept.tick) { return $new }
    $gap = ($Now - [datetime]$Kept.tick).TotalSeconds
    $unbroken = $gap -ge 0 -and $gap -le $MaxGapSec
    if ($unbroken) { $new.awake_since = $Kept.awake_since }
    if ("$($Kept.last_check)" -eq $LastCheck) {
        $new.awake_sec = [double]$Kept.awake_sec + $(if ($unbroken) { $gap } else { 0 })
        $new.alarmed_at = $Kept.alarmed_at
    }
    $new
}

# Pure: the message when the check looks dead, else $null. Said again after 6 h. An alarmed_at in
# the future (the clock was set back) does not hold it back.
function Get-StaleAlarm($Awake, [datetime]$Now, [double]$StaleMin = 150, [double]$SettleMin = 15) {
    if ($Awake.awake_sec -lt $StaleMin * 60) { return $null }
    if (($Now - [datetime]$Awake.awake_since).TotalMinutes -lt $SettleMin) { return $null }
    if ($Awake.alarmed_at) {
        $hours = ($Now - [datetime]$Awake.alarmed_at).TotalHours
        if ($hours -ge 0 -and $hours -lt 6) { return $null }
    }
    "Stall check:`nh: the check itself has stopped: last check $($Awake.last_check), $([int][Math]::Floor($Awake.awake_sec / 60)) min awake without a new one`nHub: look at the task 'Foxglove Stall Check' (last result, ops\summary.log) and fix it now. If you cannot, send the user one push notification."
}

function Read-Json([string]$Path) {
    # A read can land in the middle of the check's write: try a few times.
    foreach ($try in 1..3) {
        if (-not (Test-Path $Path)) { return $null }
        try { return (Get-Content -Raw -Encoding UTF8 $Path | ConvertFrom-Json) } catch { Start-Sleep -Milliseconds 500 }
    }
    $null
}

if ($MyInvocation.InvocationName -eq '.') { return }   # dot-sourced by a test: functions only

if (-not $ToolsDir) {
    . (Join-Path $PSScriptRoot 'stall-check.ps1')   # functions only
    $ToolsDir = Join-Path (Find-StallRoot (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))) 'worktrees\_tools'
}
if (-not (Test-Path $ToolsDir)) { New-Item -ItemType Directory -Force $ToolsDir | Out-Null }
$statusPath = Join-Path $ToolsDir 'stall-status.json'
$seenPath = Join-Path $ToolsDir 'stall-seen.json'
$awakePath = Join-Path $ToolsDir 'stall-awake.json'
if ($MaxGapSec -le 0) { $MaxGapSec = 2 * $RecheckSec + 60 }
$awake = Read-Json $awakePath
function Save-Awake { try { $awake | ConvertTo-Json | Set-Content $awakePath -Encoding UTF8 } catch {} }
$rearm = "Hub: re-arm in the background: powershell -NoProfile -ExecutionPolicy Bypass -File $PSCommandPath"
$deadline = (Get-Date).AddHours($MaxHours)
$files = New-Object IO.FileSystemWatcher $ToolsDir, 'stall-status.json'

while ($true) {
    $status = Read-Json $statusPath
    # An unreadable status is not a new check: the last one known stands.
    $lastCheck = if ($status.last_check) { "$($status.last_check)" } elseif ($awake.last_check) { "$($awake.last_check)" } else { 'never' }
    $awake = Update-AwakeState $awake $lastCheck (Get-Date) $MaxGapSec
    Save-Awake
    $new = Get-NewAlarm $status (Read-Json $seenPath) (Get-Date)
    if ($new) {
        [ordered]@{ at = (Get-Date).ToString('o'); key = $new.key; message = $new.message } | ConvertTo-Json | Set-Content $seenPath -Encoding UTF8
        Write-Output $new.message
        Write-Output $rearm
        exit 0
    }
    $dead = Get-StaleAlarm $awake (Get-Date) $StaleMin $SettleMin
    if ($dead) {   # recorded apart from stall-seen.json, so it cannot make an old alarm look new
        $awake.alarmed_at = (Get-Date).ToString('o')
        Save-Awake
        Write-Output $dead
        Write-Output $rearm
        exit 0
    }
    $left = ($deadline - (Get-Date)).TotalMilliseconds
    if ($left -le 0) { break }
    $null = $files.WaitForChanged([IO.WatcherChangeTypes]::All, [int][Math]::Max(1, [Math]::Min($left, $RecheckSec * 1000)))
}
$checked = if ($status.last_check) { $status.last_check } else { 'never' }
Write-Output "Stall watch: nothing new in $MaxHours h; last check ran $checked (older than 2 h: look at the task 'Foxglove Stall Check')."
Write-Output $rearm
