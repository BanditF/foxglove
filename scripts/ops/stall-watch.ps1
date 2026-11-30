# MIT. The Hub's end of the stall check. The Hub runs this as a background command; it waits on
# stall-status.json (written hourly by stall-check.ps1 from Task Scheduler, no model involved),
# prints the first new alarm or freeze_lifted and exits, which wakes the Hub. The Hub then re-arms it.
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\ops\stall-watch.ps1 [-MaxHours 12]
# A waiting watch costs no Claude tokens. It ends by itself after -MaxHours (also a wake, to re-arm).
# stall-seen.json records the last alarm printed; the same alarm (ignoring minute and GB counts) is
# not printed again for 6 h. Not a cross-session message: the app holds one from a sender in another
# permission mode, and a headless sender gets no approval (tested 11/30).
param(
    [string]$ToolsDir,          # default: <Root>\worktrees\_tools
    [double]$MaxHours = 12,
    [int]$RecheckSec = 300      # a missed file event is picked up after this long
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
$rearm = "Hub: re-arm in the background: powershell -NoProfile -ExecutionPolicy Bypass -File $PSCommandPath"
$deadline = (Get-Date).AddHours($MaxHours)
$files = New-Object IO.FileSystemWatcher $ToolsDir, 'stall-status.json'

while ($true) {
    $status = Read-Json $statusPath
    $new = Get-NewAlarm $status (Read-Json $seenPath) (Get-Date)
    if ($new) {
        [ordered]@{ at = (Get-Date).ToString('o'); key = $new.key; message = $new.message } | ConvertTo-Json | Set-Content $seenPath -Encoding UTF8
        Write-Output $new.message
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
