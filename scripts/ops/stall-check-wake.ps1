# MIT. Hourly stall check, run by Task Scheduler (register-stall-check.ps1): runs stall-check.ps1 and
# wakes Claude ONLY when `action` is not none. A quiet hour costs no Claude tokens at all.
#   none            nothing.
#   alarm           one message to the Hub (the alarm lines).
#   freeze_lifted   one message to the Hub (game over, resume Planner and On-call).
# The wake is `claude -p` with the exact message text already written here, so Claude only relays it.
# A headless run reaches desktop sessions by name (ListAgents), not by the app's local_ ids.
# Delivery is checked: only a successful SendMessage result counts. Each wake writes
# stall-delivery.json (next to stall-status.json) and one ops summary.log line, and a failed one
# exits 1, which Task Scheduler shows as the task's last result.
#   powershell -File scripts\ops\stall-check-wake.ps1 -TestAlarm    sends a test alarm now
# Tests (window-free): -ActionFile feeds a fake stall-check result, -DryRun prints instead of acting,
# -ClaudeExe can point at a stub, -OutDir redirects stall-delivery.json.
param(
    [string]$Script = (Join-Path $PSScriptRoot 'stall-check.ps1'),
    [string]$TaskName,        # unused; older registrations still pass it
    [string]$HubName,         # start of the Hub session's name; default '1 <middle dot> Hub'
    [string]$ClaudeExe,
    [string]$ActionFile,
    [string]$OutDir,          # default: <Root>\worktrees\_tools
    [string]$BundledRoot = (Join-Path $env:LOCALAPPDATA 'Claude-Data'),
    [switch]$TestAlarm,
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'

if (-not $HubName) { $HubName = '1 ' + [char]0x00B7 + ' Hub' }

# The desktop app's own claude.exe lives in a versioned folder that changes with every update, so it
# is looked up each run: <BundledRoot>\<profile>\claude-code\<version>\<hash>\claude.exe, newest first.
function Find-Bundled([string]$Base) {
    @(Get-ChildItem (Join-Path $Base '*\claude-code\*\*\claude.exe') -ErrorAction SilentlyContinue |
        Sort-Object @{ e = { try { [version]$_.Directory.Parent.Name } catch { [version]'0.0' } } }, LastWriteTime -Descending |
        ForEach-Object { $_.FullName }) | Select-Object -First 1
}

function Find-Claude([string]$Given, [string]$Base = $BundledRoot) {
    $c = @($Given, $env:FOXGLOVE_CLAUDE_EXE, (Find-Bundled $Base)) + @((Get-Command claude -ErrorAction SilentlyContinue).Source) +
         @("$env:USERPROFILE\.local\bin\claude.exe", "$env:APPDATA\npm\claude.cmd")
    foreach ($p in $c) { if ($p -and (Test-Path $p)) { return $p } }
    return $null
}

# Pure: the stall-check result in, what to do out. $null when nothing is to be done.
function Get-WakePlan($d) {
    switch ($d.action) {
        'alarm' {
            $lines = @($d.alarm.lines); if (-not $lines.Count) { $lines = @($d.lines) }
            return @{ message = ("Stall check:`n" + ($lines -join "`n") + "`nHub: fix it now (a usage limit: switch that session or agent to another model). If you cannot, send the user one push notification.") }
        }
        'freeze_lifted' { return @{ message = 'Stall check: game over, freeze lifted. Resume Planner and On-call.' } }
        default { return $null }
    }
}

# The stream-json lines of the headless run in; $true only if a SendMessage call came back successful.
function Test-Delivered([string[]]$Stream) {
    $ids = @{}
    foreach ($l in $Stream) {
        try { $o = $l | ConvertFrom-Json } catch { continue }
        foreach ($c in @($o.message.content)) {
            if ($c.type -eq 'tool_use' -and $c.name -eq 'SendMessage') { $ids[$c.id] = $true }
            elseif ($c.type -eq 'tool_result' -and $ids[$c.tool_use_id] -and -not $c.is_error) {
                $body = (@($c.content) | ForEach-Object { if ($_ -is [string]) { $_ } else { $_.text } }) -join ' '
                if ($body -match '"success"\s*:\s*true') { return $true }
            }
        }
    }
    $false
}

if ($MyInvocation.InvocationName -eq '.') { return }   # dot-sourced by a test: functions only

$raw = if ($TestAlarm) { '{"action":"alarm","alarm":{"lines":["TEST ALARM, nothing is stalled. Hub: send the user one push notification saying the stall alarm test arrived, then stop."]}}' }
elseif ($ActionFile) { Get-Content $ActionFile -Raw } else {
    (& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $Script | Out-String)
}
$start = $raw.IndexOf('{')
if ($start -lt 0) { Write-Host 'stall-check printed no JSON; nothing to do'; exit 0 }
$d = $raw.Substring($start) | ConvertFrom-Json
$plan = Get-WakePlan $d
if (-not $plan) { Write-Host "action $($d.action): no wake"; exit 0 }

$claude = Find-Claude $ClaudeExe
$prompt = "Call ListAgents once. Then send exactly ONE message with the SendMessage tool to the session whose name starts with '$HubName', with exactly this text (lines are separated by ' // ', keep them), then stop. If no session name starts with that, send nothing. Do nothing else. TEXT: $($plan.message -replace '\s*\r?\n', ' // ' -replace '"', "'")"
if ($DryRun) { Write-Host "DRYRUN action $($d.action); claude=$claude"; Write-Host $prompt; exit 0 }

. (Join-Path $PSScriptRoot 'ops-common.ps1')
if (-not $OutDir) {
    . $Script   # functions only
    $OutDir = Join-Path (Find-StallRoot (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))) 'worktrees\_tools'
}
if (-not (Test-Path $OutDir)) { New-Item -ItemType Directory -Force $OutDir | Out-Null }
# An identical alarm that already arrived is not sent again for 6 h (a stopped session stays listed
# for hours). A failed send is retried on the next run.
$last = Join-Path $OutDir 'stall-delivery.json'
if ($d.action -eq 'alarm' -and -not $TestAlarm -and (Test-Path $last)) {
    try { $p = Get-Content -Raw -Encoding UTF8 $last | ConvertFrom-Json } catch { $p = $null }
    if ($p.delivered -and $p.message -eq $plan.message -and ((Get-Date) - [datetime]$p.at).TotalHours -lt 6) { Write-Host 'same alarm already delivered; no wake'; exit 0 }
}
$ok = $false; $why = 'timed out'
function Save-Delivery { [ordered]@{ at = (Get-Date).ToString('o'); delivered = $ok; why = $why; claude = $claude; message = $plan.message } |
        ConvertTo-Json | Set-Content (Join-Path $OutDir 'stall-delivery.json') -Encoding UTF8 }
Save-Delivery   # stays "not delivered" if the watchdog ends this run
Start-OpsJob -Name 'stall-wake' -TimeLimitSec 240 -SkipGameCheck
$why = ''
if (-not $claude) { $why = 'claude.exe not found' }
else {
    try {
        $ErrorActionPreference = 'Continue'   # claude's stderr must not end the script
        Set-Location ([IO.Path]::GetTempPath())   # its transcript must not count as project progress
        $stream = @(& $claude -p $prompt --model haiku --allowedTools ListAgents SendMessage --max-turns 6 --output-format stream-json --verbose 2>$null)
        $code = $LASTEXITCODE
        $ok = Test-Delivered $stream
        if (-not $ok) { $why = "no successful SendMessage (claude exit $code)" }
    } catch { $why = "claude failed to start: $($_.Exception.Message)" }
}
Save-Delivery
$line = if ($ok) { "action $($d.action): delivered to the Hub" } else { "action $($d.action): NOT DELIVERED, $why" }
Stop-OpsJob -Status $(if ($ok) { 'ok' } else { 'failed' }) -Text $line -Code $(if ($ok) { 0 } else { 1 })
