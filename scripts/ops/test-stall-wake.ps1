# MIT. Window-free tests for scripts/ops/stall-check-wake.ps1: fake stall-check results (JSON files), a stub
# claude (a .cmd that records its arguments and replays a stream). Nothing real is launched or changed.
#   powershell -File scripts\ops\test-stall-wake.ps1
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$fails = 0
function Check([string]$name, $cond) { if ($cond) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:fails++ } }
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("stall-wake-test-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $tmp | Out-Null
$ps = (Get-Command powershell).Source
$s = Join-Path $here 'stall-check-wake.ps1'
$stub = Join-Path $tmp 'claude-stub.cmd'
$called = Join-Path $tmp 'called.txt'
$reply = Join-Path $tmp 'reply.txt'
Set-Content $stub "@echo %* > `"$called`"`r`n@type `"$reply`"" -Encoding ASCII
Set-Content $reply '{}' -Encoding ASCII
$sent = @('{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"SendMessage","input":{}}]}}',
    '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"{\"success\":true}"}]}]}}')
$env:FOXGLOVE_OPS_DIR = Join-Path $tmp 'ops'
$out = Join-Path $tmp 'out'; $delivery = Join-Path $out 'stall-delivery.json'
function Run([string]$json, [switch]$Dry) {
    $f = Join-Path $tmp 'action.json'; Set-Content $f $json -Encoding UTF8
    Remove-Item $called -ErrorAction SilentlyContinue
    $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $s, '-ActionFile', $f, '-ClaudeExe', $stub, '-OutDir', $out, '-TaskName', 'old registration')
    if ($Dry) { $a += '-DryRun' }
    & $ps @a 2>&1 | Out-String
}
try {
    . $s
    Check 'plan: none -> nothing' ($null -eq (Get-WakePlan ([pscustomobject]@{ action = 'none' })))
    $p = Get-WakePlan ([pscustomobject]@{ action = 'alarm'; alarm = [pscustomobject]@{ lines = @('a: 120 min', 'e: 40 GB') } })
    Check 'plan: alarm carries every line and what the Hub does' ($p.message.StartsWith("Stall check:`na: 120 min`ne: 40 GB`n") -and $p.message -match 'push notification')
    Check 'plan: freeze_lifted message' ((Get-WakePlan ([pscustomobject]@{ action = 'freeze_lifted' })).message -match 'freeze lifted')
    Check 'delivered: successful SendMessage' (Test-Delivered $sent)
    Check 'delivered: no call is not delivered' (-not (Test-Delivered @('{"type":"assistant","message":{"content":[{"type":"text","text":"success true"}]}}')))
    Check 'delivered: a failed call is not delivered' (-not (Test-Delivered @($sent[0], ($sent[1] -replace 'true', 'false'))))
    $b = Join-Path $tmp 'bundle'
    foreach ($v in '2.1.99\aa', '2.1.331\bb') { New-Item -ItemType Directory (Join-Path $b "claude_x\claude-code\$v") | Out-Null; Set-Content (Join-Path $b "claude_x\claude-code\$v\claude.exe") 'x' }
    Check 'claude: a stale given path falls through to the newest bundled one' ((Find-Claude 'C:\no\such\claude.exe' $b) -like '*2.1.331*')

    $o = Run '{"action":"none"}'
    Check 'none: exit 0, claude not called' ($LASTEXITCODE -eq 0 -and -not (Test-Path $called) -and $o -match 'no wake')
    $o = Run '{"action":"alarm","alarm":{"lines":["a: 120 min"]}}'
    Check 'alarm: claude asked to message the Hub by name' ((Test-Path $called) -and ((Get-Content $called -Raw) -match 'ListAgents') -and ((Get-Content $called -Raw) -match 'Hub') -and ((Get-Content $called -Raw) -match 'SendMessage'))
    Check 'alarm: no SendMessage result -> exit 1, recorded' ($LASTEXITCODE -eq 1 -and -not (Get-Content -Raw $delivery | ConvertFrom-Json).delivered)
    Set-Content $reply $sent -Encoding ASCII
    $o = Run '{"action":"alarm","alarm":{"lines":["a: 120 min"]}}'
    Check 'alarm: delivered -> exit 0, recorded' ($LASTEXITCODE -eq 0 -and (Get-Content -Raw $delivery | ConvertFrom-Json).delivered)
    $o = Run '{"action":"alarm","alarm":{"lines":["a: 120 min"]}}'
    Check 'alarm: the same one is not sent twice' (-not (Test-Path $called) -and $o -match 'already delivered')
    $o = Run '{"action":"alarm","alarm":{"lines":["a: 180 min"]}}'
    Check 'alarm: a changed one is sent' (Test-Path $called)
    $o = Run '{"action":"freeze_lifted"}' -Dry
    Check 'freeze_lifted (dry): message, claude not called' ($o -match 'freeze lifted' -and -not (Test-Path $called))
    $o = Run 'not json at all'
    Check 'garbage: exit 0, nothing called' ($LASTEXITCODE -eq 0 -and -not (Test-Path $called))

    # Launcher text: register -WhatIf changes nothing and the script parses.
    $r = Join-Path $here 'register-stall-check.ps1'
    $err = $null; [void][System.Management.Automation.Language.Parser]::ParseFile($r, [ref]$null, [ref]$err)
    Check 'register script parses' (-not $err)
    $w = & $ps -NoProfile -File $r -WhatIf 2>&1 | Out-String
    Check 'register -WhatIf names the launcher' ($w -match 'would write .*stall-check-hidden\.vbs')
}
finally { Remove-Item Env:FOXGLOVE_OPS_DIR -ErrorAction SilentlyContinue; Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
if ($fails) { Write-Host "$fails FAILED"; exit 1 }
Write-Host 'all passed'
