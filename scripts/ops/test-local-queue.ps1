# MIT. Window-free tests for tools/local-queue.ps1 (#1128). Stubs only: a fake gh, a fake local-llm
# wrapper, a fake game-check and a fake lms.exe. No model, no LM Studio, no network, no real gh.
# Run by test-ops.ps1 (and so by check.ps1). Exit 0 if all pass.
#   powershell -File scripts\ops\test-local-queue.ps1
# -Part 1|2|3 runs one third of the checks (each part builds its own stubs and scratch folder, so test-ops.ps1 can run the three at once);
# the default 0 runs all of them, in order.
param([ValidateRange(0, 3)][int]$Part = 0)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
. (Join-Path $here 'ops-common.ps1')   # Invoke-HiddenText / Start-Hidden: every child below runs with no console window
$queue = Join-Path $here '..\..\tools\local-queue.ps1'
$fails = 0
function Check([string]$name, $cond) {
    if ($cond) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:fails++ }
}
# Scratch lives under the worktree's target folder (git-ignored), never in %TEMP%.
$scratchRoot = Join-Path $here '..\..\target\test-scratch'
New-Item -ItemType Directory -Force $scratchRoot | Out-Null
$tmp = Join-Path ([IO.Path]::GetFullPath($scratchRoot)) ("lq-test-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $tmp | Out-Null
$ps = (Get-Command powershell).Source
$env:FOXGLOVE_OPS_DIR = Join-Path $tmp 'ops'
$env:LQ_DIR = $tmp
$env:LQ_HUB_CODE = '0'
$env:FOXGLOVE_TEST_MODE = '1'   # the stub overrides (-HideoutExe, LQ_ALLOW_ANY_HIDEOUT_EXE) are honoured only under test mode (#1832)
$env:LQ_ALLOW_ANY_HIDEOUT_EXE = '1'   # the stubs are .cmd files; the name rule is tested on its own below
$env:LQ_SERVER_UP = '0'   # never probe the real LM Studio port (a pilot may have left it up)
$env:FOXGLOVE_GPU_LOCK = Join-Path $tmp 'env-gpu.lock'   # a run that forgot -GpuLock never touches the real lock file
try {
    # --- stubs ---
    $stub = Join-Path $tmp 'stub'; New-Item -ItemType Directory $stub | Out-Null
    Copy-Item (Join-Path $here 'ops-common.ps1') $stub
    # game-check: exit 3 once its call counter reaches $env:LQ_GAME_AT (0 = never).
    Set-Content -Encoding UTF8 (Join-Path $stub 'game-check.ps1') @'
param([switch]$Quiet, [switch]$Reason)
$f = Join-Path $env:LQ_DIR 'game-calls.txt'
$n = 1 + [int]$(if (Test-Path $f) { Get-Content $f } else { 0 })
Set-Content $f $n
# -Reason prints the reason line (#1994): $env:LQ_GAME_SAY, default a game
if ([int]$env:LQ_GAME_AT -gt 0 -and $n -ge [int]$env:LQ_GAME_AT) { if ($Reason) { Write-Output $(if ($env:LQ_GAME_SAY) { $env:LQ_GAME_SAY } else { 'held: game running (stub.exe)' }) }; exit 3 }
exit 0
'@
    # fake gh.ps1 behind gh.cmd: list prints $LQ_DIR\issues.json; comment/edit are logged, bodies kept.
    Set-Content (Join-Path $stub 'gh.cmd') "@echo off`r`npowershell -NoProfile -ExecutionPolicy Bypass -File `"%~dp0gh.ps1`" %*`r`nexit /b %ERRORLEVEL%"
    Set-Content -Encoding UTF8 (Join-Path $stub 'gh.ps1') @'
Add-Content (Join-Path $env:LQ_DIR 'gh.log') ($args -join ' ')
if ($args[0] -eq 'issue' -and $args[1] -eq 'list') { Get-Content -Raw (Join-Path $env:LQ_DIR 'issues.json'); exit 0 }
if ($args[0] -eq 'issue' -and $args[1] -eq 'comment') {
    $i = [array]::IndexOf($args, '-F'); Copy-Item $args[$i + 1] (Join-Path $env:LQ_DIR ("comment-$($args[2]).txt")); exit 0 }
exit 0
'@
    # fake wrapper: modes via $env:LQ_LLM = ok | long | hang | fail | game | hang-foreign | game-foreign. Logs its args and the prompt;
    # llm-env.log holds what the queue told it (own identifier | lock-held word | model to use as it is | whether it could lock the
    # GPU lock file itself: busy = the queue holds it). A wrapper that carries SD5 reads $env:FOXGLOVE_LLM_IDENTIFIER and loads with --identifier
    Set-Content -Encoding UTF8 (Join-Path $stub 'llm.ps1') @'
param([string[]]$PromptFile, [string[]]$OutFile, [string]$Model, [int]$TimeoutSec, [string]$Task)
# an updated wrapper loads with --identifier $env:FOXGLOVE_LLM_IDENTIFIER (the queue looks for both)
Add-Content (Join-Path $env:LQ_DIR 'llm.log') "$Task|$Model|$TimeoutSec|$((Get-Process -Id $PID).PriorityClass)"
$probe = 'free'
try { $f = New-Object IO.FileStream($env:LQ_GPU_LOCK, 'OpenOrCreate', 'ReadWrite', 'ReadWrite'); try { $f.Lock(0, 1); $f.Unlock(0, 1) } catch { $probe = 'busy' } finally { $f.Dispose() } } catch { $probe = 'error' }
Add-Content (Join-Path $env:LQ_DIR 'llm-env.log') "$env:FOXGLOVE_LLM_IDENTIFIER|$env:FOXGLOVE_GPU_LOCK_HELD|$env:FOXGLOVE_LLM_USE_LOADED|$probe"
Copy-Item $PromptFile[0] (Join-Path $env:LQ_DIR ("prompt-" + [IO.Path]::GetFileName($PromptFile[0])))
# the wrapper "starts the server" (lms ps answers from now on) and loads: its own model, and (unless $OwnOnly) another app's
function Show-Loaded([switch]$OwnOnly) { $own = $env:FOXGLOVE_LLM_IDENTIFIER; Remove-Item (Join-Path $env:LQ_DIR 'ps-fail.flag') -ErrorAction SilentlyContinue
    $l = @(@{ identifier = $own; modelKey = $Model }); if (-not $OwnOnly) { $l += @{ identifier = 'thicket-job'; modelKey = 'other/model' } }
    ConvertTo-Json -Compress -InputObject $l | Set-Content (Join-Path $env:LQ_DIR 'ps.json') }
# what the real wrapper prints after a reply: the usage field's counts (a mock reply here)
if (@('ok', 'long', 'cap') -contains $env:LQ_LLM) { Write-Host 'local-llm: x (tokens: prompt=120 completion=45 reasoning=30; cap 1500, think=False, 3 s)' }
switch ($env:LQ_LLM) {
    'hang' { Start-Sleep -Seconds 60 }
    'hang-foreign' { Show-Loaded; Set-Content (Join-Path $env:LQ_DIR 'ready.txt') 'loaded'; Start-Sleep -Seconds 60 }   # ready.txt: the foreign model is listed, from here a kill is meaningful
    'leave-own' { Show-Loaded -OwnOnly; "FAIL one: boom" | Set-Content $OutFile[0]; exit 0 }
    'exit4' { exit 4 }
    'exit5' { exit 5 }
    'cap' { exit 6 }
    'fail' { exit 1 }
    'game' { exit 3 }
    'busy' { Write-Host 'local-llm: refusing to run, busy: GPU 62%'; exit 3 }
    'game-foreign' { Show-Loaded; exit 3 }
    'wide' { "short`n" + ('w' * 200) + "`nshort again" | Set-Content $OutFile[0]; exit 0 }
    'long' { 1..40 | ForEach-Object { "line $_" } | Set-Content $OutFile[0]; exit 0 }
    default { "FAIL one: boom`nsecond line" | Set-Content $OutFile[0]; exit 0 }
}
'@
    # a wrapper from before SD5: the same stub without the variable's name anywhere in it
    Set-Content -Encoding UTF8 (Join-Path $stub 'llm-old.ps1') ((Get-Content -Raw (Join-Path $stub 'llm.ps1')) -replace 'FOXGLOVE_LLM_IDENTIFIER', 'FOXGLOVE_NOT_THE_NAME')
    # fake lms: logs every call; `ps --json` answers with $LQ_DIR\ps.json (nothing loaded when there is none) and fails while
    # $LQ_DIR\ps-fail.flag exists (a server that is down: the tool can't reach it)
    Set-Content (Join-Path $stub 'lms.cmd') @(
        '@echo off', 'echo %* >> "%LQ_DIR%\lms.log"',
        'if "%1"=="ps" if exist "%LQ_DIR%\ps-fail.flag" exit /b 1',
        'if "%1"=="ps" if exist "%LQ_DIR%\ps.json" type "%LQ_DIR%\ps.json"',
        'if "%1"=="ps" if not exist "%LQ_DIR%\ps.json" echo []',
        'exit /b 0')
    # fake hideout: a .cmd whose text carries "--gaming" (so the capability probe passes). Every run is logged.
    # Exit code = %LQ_HUB_CODE%; LQ_HUB_ON_AT=n makes the n-th and later runs exit 3; LQ_HUB_CODE=hang sleeps (ping, 31 s).
    Set-Content (Join-Path $stub 'hideout-new.cmd') @(
        '@echo off', 'echo %* >> "%LQ_DIR%\hub.log"', 'rem --gaming',
        'if "%LQ_HUB_CODE%"=="hang" ping -n 31 127.0.0.1 >nul',
        'if "%LQ_HUB_CODE%"=="hang" exit /b 0',
        'set n=0', 'if exist "%LQ_DIR%\hub.cnt" set /p n=<"%LQ_DIR%\hub.cnt"', 'set /a n+=1', '>"%LQ_DIR%\hub.cnt" echo %n%',
        'if not "%LQ_HUB_ON_AT%"=="0" if %n% GEQ %LQ_HUB_ON_AT% exit /b 3',
        'exit /b %LQ_HUB_CODE%')
    # an older hideout: no "--gaming" anywhere in it. Running it at all is a failure (it would start Hideout).
    Set-Content (Join-Path $stub 'hideout-old.cmd') "@echo off`r`necho %* >> `"%LQ_DIR%\hub.log`"`r`nexit /b 0"
    $script:hubExe = Join-Path $stub 'hideout-new.cmd'
    $gpu = Join-Path $tmp 'gpu.lock'; $env:LQ_GPU_LOCK = $gpu
    $wbRec = Join-Path $tmp 'workbench-local-loads.json'; $hubRec = Join-Path $tmp 'hub-local-services.json'
    $log = Join-Path $tmp 'logs'; New-Item -ItemType Directory $log | Out-Null
    $sharedLogs = Join-Path $tmp 'worktrees\_logs'; New-Item -ItemType Directory -Force $sharedLogs | Out-Null   # the shared _logs: tests never read the real one
    $myLog = Join-Path $log 'gate.log'; Set-Content $myLog "test a ... ok`ntest b ... FAILED`n"
    $issuesFile = Join-Path $tmp 'issues.json'
    function Set-Issues($arr) { $arr | ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 $issuesFile }
    function Issue($n, $body, $labels = @('compute:local-llm')) { @{ number = $n; title = "t$n"; body = $body; labels = @($labels | ForEach-Object { @{ name = $_ } }) } }
    # The fake server: '1' = answers (HTTP probe up, lms ps works), '0' = down (probe down, lms ps fails). The probe value may be
    # set apart from the tool by writing $env:LQ_SERVER_UP directly after.
    function Set-Up($v) { $env:LQ_SERVER_UP = $v; $f = Join-Path $tmp 'ps-fail.flag'; if ($v -like '0*') { Set-Content $f 'down' } else { Remove-Item $f -ErrorAction SilentlyContinue } }
    function Test-LockFree { $lf = New-Object IO.FileStream($gpu, 'OpenOrCreate', 'ReadWrite', 'ReadWrite'); $ok = $true; try { $lf.Lock(0, 1); $lf.Unlock(0, 1) } catch { $ok = $false } finally { $lf.Dispose() }; $ok }
    function Reset-State { Remove-Item (Join-Path $tmp '*.txt'), (Join-Path $tmp '*.log'), (Join-Path $tmp '*.cnt'), (Join-Path $tmp 'ps.json'), $wbRec, $hubRec -ErrorAction SilentlyContinue; Set-Up '0'; $script:llmScript = 'llm.ps1'; $env:LQ_GAME_AT = '0'; $env:LQ_LLM = 'ok'; $env:LQ_HUB_CODE = '0'; $env:LQ_HUB_ON_AT = '0'; $env:LQ_ALLOW_ANY_HIDEOUT_EXE = '1'; $script:hubExe = Join-Path $stub 'hideout-new.cmd' }
    function Run-Queue([string[]]$More = @()) {
        $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $queue, '-OpsScripts', $stub, '-Gh', (Join-Path $stub 'gh.cmd'),
            '-LlmScript', (Join-Path $stub $script:llmScript), '-Lms', (Join-Path $stub 'lms.cmd'), '-AllowRoot', $log, '-LogsDir', $sharedLogs, '-HideoutExe', $script:hubExe,
            '-GpuLock', $gpu, '-WorkbenchRecord', $wbRec, '-HubRecord', $hubRec) + $More
        $script:out = Invoke-HiddenText $ps $a
        $script:code = $LASTEXITCODE
    }
    function Set-Loaded($arr) { ConvertTo-Json -Compress -InputObject @($arr) | Set-Content -Encoding UTF8 (Join-Path $tmp 'ps.json') }
    function Loaded($id, $key = 'qwen/qwen4-35b-a3b') { @{ identifier = $id; modelKey = $key } }
    function Read-Log($n) { $p = Join-Path $tmp $n; if (Test-Path $p) { @(Get-Content $p) } else { @() } }

    # --- pure functions ---
    $oneJob = @((Issue 1 "type: log-triage`ninput: gate.log"))   # shared by every part
    . $queue -OpsScripts $stub
    if ($Part -in 0, 1) {
    # (F6 S5) the Workbench's record: lab override, else the hub's app-data root once migrated.json is there, else the old folder
    $wbHub = Join-Path $tmp 'wbhub'; New-Item -ItemType Directory -Force (Join-Path $wbHub 'app-data\hideout.workbench'), (Join-Path $wbHub 'workbench') | Out-Null
    $wbEnv = @{ HIDEOUT_HOME = $wbHub }
    Check 'record: before the move it is the old folder' ((Get-WorkbenchDataDir $wbEnv) -eq (Join-Path $wbHub 'workbench'))
    Set-Content (Join-Path $wbHub 'app-data\hideout.workbench\migrated.json') '{}'
    Check 'record: after the move it is the hub app-data root' ((Get-WorkbenchDataDir $wbEnv) -eq (Join-Path $wbHub 'app-data\hideout.workbench'))
    Check 'record: an unmarked handed root is not trusted' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $wbHub; HIDEOUT_DATA_ROOT = (Join-Path $tmp 'nohanded') }) -eq (Join-Path $wbHub 'app-data\hideout.workbench'))
    # the stale list in the old folder is never read once the root is live; the new root's list is
    $wbOldList = Join-Path $wbHub 'workbench\local-loads.json'; $wbNewList = Join-Path $wbHub 'app-data\hideout.workbench\local-loads.json'
    Set-Content $wbOldList '{"loads":[{"identifier":"stale-old"}]}'; Set-Content $wbNewList '{"loads":[{"identifier":"fresh-new"}]}'
    $oldStamp = (Get-Item $wbOldList).LastWriteTimeUtc
    Check 'record: moved, the queue reads the NEW root list, not the stale old one' XX
    Check 'record: reading never writes the old folder' ((Get-Item $wbOldList).LastWriteTimeUtc -eq $oldStamp -and @(Get-ChildItem (Join-Path $wbHub 'workbench')).Count -eq 1)
    # never moved: no marker anywhere, the old folder
    $nmHub = Join-Path $tmp 'nmhub'; New-Item -ItemType Directory -Force (Join-Path $nmHub 'workbench') | Out-Null
    Check 'record: never moved (no app-data at all) is the old folder' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $nmHub }) -eq (Join-Path $nmHub 'workbench'))
    # unfinished copy: sentinel and no marker = the old folder stays live, the root is not read
    $ufHub = Join-Path $tmp 'ufhub'; New-Item -ItemType Directory -Force (Join-Path $ufHub 'app-data\hideout.workbench'), (Join-Path $ufHub 'workbench') | Out-Null
    Set-Content (Join-Path $ufHub 'app-data\hideout.workbench\migrating.partial') ''
    Check 'record: an unfinished copy keeps the old folder' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $ufHub }) -eq (Join-Path $ufHub 'workbench'))
    Set-Content (Join-Path $ufHub 'app-data\hideout.workbench\migrated.json') '{}'
    Check 'record: sentinel left beside the marker: the marker wins' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $ufHub }) -eq (Join-Path $ufHub 'app-data\hideout.workbench'))
    # HIDEOUT_DATA_ROOT: the handed folder, once it holds the marker
    $hdRoot = Join-Path $tmp 'handed-root'; New-Item -ItemType Directory -Force $hdRoot | Out-Null; Set-Content (Join-Path $hdRoot 'migrated.json') '{}'
    Check 'record: a marked HIDEOUT_DATA_ROOT wins over the hub folder' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $wbHub; HIDEOUT_DATA_ROOT = $hdRoot }) -eq $hdRoot)
    Check 'record: a relative HIDEOUT_DATA_ROOT is ignored' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $nmHub; HIDEOUT_DATA_ROOT = 'handed-root' }) -eq (Join-Path $nmHub 'workbench'))
    Check 'record: a HIDEOUT_DATA_ROOT with .. is ignored' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $nmHub; HIDEOUT_DATA_ROOT = "$tmp\x\..\handed-root" }) -eq (Join-Path $nmHub 'workbench'))
    Check 'record: a network HIDEOUT_DATA_ROOT is ignored' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $nmHub; HIDEOUT_DATA_ROOT = '\server\share\root' }) -eq (Join-Path $nmHub 'workbench'))
    $hdLink = Join-Path $tmp 'handed-link'; New-Item -ItemType Junction -Path $hdLink -Target $hdRoot | Out-Null
    Check 'record: a junction as HIDEOUT_DATA_ROOT is ignored' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $nmHub; HIDEOUT_DATA_ROOT = $hdLink }) -eq (Join-Path $nmHub 'workbench'))
    (Get-Item -LiteralPath $hdLink -Force).Delete()
    $hdPart = Join-Path $tmp 'handed-partial'; New-Item -ItemType Directory -Force $hdPart | Out-Null; Set-Content (Join-Path $hdPart 'migrating.partial') ''
    Check 'record: an unfinished HIDEOUT_DATA_ROOT keeps the old folder' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $wbHub; HIDEOUT_DATA_ROOT = $hdPart }) -eq (Join-Path $wbHub 'workbench'))
    Check 'record: -WorkbenchRecord still overrides the resolution' ($(& { $WorkbenchRecord = 'C:\x\y.json'; Get-WorkbenchRecordPath }) -eq 'C:\x\y.json')
    $labHub = Join-Path $tmp 'labhub'; New-Item -ItemType Directory -Force (Join-Path $labHub 'lab-app-data\hideout.workbench') | Out-Null
    Set-Content (Join-Path $labHub 'lab-app-data\hideout.workbench\migrated.json') '{}'
    Check 'record: a lab hub keeps the root in lab-app-data' ((Get-WorkbenchDataDir @{ HIDEOUT_CONFIG_DIR = $labHub }) -eq (Join-Path $labHub 'lab-app-data\hideout.workbench'))
    $dirHub = Join-Path $tmp 'dirhub'; New-Item -ItemType Directory -Force (Join-Path $dirHub 'app-data\hideout.workbench\migrated.json') | Out-Null
    Check 'record: a folder named migrated.json is not the marker' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $dirHub }) -eq (Join-Path $dirHub 'workbench'))
    Check 'record: FOXGLOVE_CONFIG_DIR still wins' ((Get-WorkbenchDataDir @{ HIDEOUT_HOME = $wbHub; FOXGLOVE_CONFIG_DIR = 'C:\lab' }) -eq 'C:\lab\workbench')
    $s = Get-JobSpec ([pscustomobject]@{ number = 7; title = 'x'; body = "intro`r`ntype: log-triage`r`ninput: ``C:\a\b.log```r`nprompt: focus on rust"; labels = @(@{ name = 'compute:local-llm' }) })
    Check 'spec: type, input and prompt parsed' ($s.Type -eq 'log-triage' -and $s.Input -eq 'C:\a\b.log' -and $s.Prompt -eq 'focus on rust')
    Check 'skip: runnable job has no reason' (-not (Get-SkipReason $s))
    Check 'skip: local-review' ((Get-SkipReason ([pscustomobject]@{ Labels = @('local-review'); Type = 'log-triage'; Input = 'x' })) -match 'local-review')
    Check 'skip: needs-claude' ((Get-SkipReason ([pscustomobject]@{ Labels = @('needs-claude'); Type = 'log-triage'; Input = 'x' })) -match 'needs-claude')
    Check 'skip: unknown type' ((Get-SkipReason ([pscustomobject]@{ Labels = @(); Type = 'poem'; Input = 'x' })) -match 'unknown type')
    Check 'skip: log-triage needs input' ((Get-SkipReason ([pscustomobject]@{ Labels = @(); Type = 'log-triage'; Input = $null; Prompt = 'p' })) -match 'needs input')
    Check 'skip: other types need input or prompt' ((Get-SkipReason ([pscustomobject]@{ Labels = @(); Type = 'release-notes'; Input = $null; Prompt = $null })) -match 'needs input')
    $c = Format-Comment ((1..40 | ForEach-Object { "l$_" }) -join "`n") 'm1'
    Check 'comment: marker and at most 20 lines' (@($c -split "`n").Count -eq 20 -and $c.StartsWith('Local LLM draft (needs review): m1'))
    }

    if ($Part -in 0, 1) {
    # --- queue list and skips ---
    Reset-State
    Set-Issues @(
        (Issue 1 "type: log-triage`ninput: gate.log"),
        (Issue 2 "type: log-triage`ninput: gate.log" @('compute:local-llm', 'local-review')),
        (Issue 3 "type: poem`nprompt: x"),
        (Issue 4 "type: log-triage`ninput: C:\Windows\win.ini"))
    Run-Queue @('-List')
    Check 'list: exit 0, runs nothing' ($code -eq 0 -and -not (Read-Log 'llm.log').Count -and -not ((Read-Log 'gh.log') -match 'comment|edit'))
    Check 'list: shows run and skips' ($out -match '#1 .*would run' -and $out -match '#2 .*local-review' -and $out -match "#3 .*unknown type 'poem'" -and $out -match '#4 .*refused \(absolute')
    Reset-State
    Run-Queue @('-DryRun')
    Check 'dry run: nothing runs or posts' ($code -eq 0 -and -not (Read-Log 'llm.log').Count -and -not ((Read-Log 'gh.log') -match 'comment|edit') -and $out -match 'dry run: no game')

    # --- a real batch on the stubs ---
    Reset-State
    Run-Queue
    $gl = (Read-Log 'gh.log') -join "`n"
    Check 'batch: exit 0, one job posted, three skipped' ($code -eq 0 -and $out -match 'posted 1, skipped 3, failed 0')
    Check 'batch: reads the labelled open issues' ($gl -match 'issue list -R BanditF/foxglove -l compute:local-llm --state open --json number,title,body,labels')
    Check 'batch: comment then local-review label, no close' ($gl -match 'issue comment 1 ' -and $gl -match 'issue edit 1 .*--add-label local-review' -and $gl -notmatch 'close|merge')
    $cm = @(Read-Log 'comment-1.txt')
    Check 'batch: comment is marked and at most 20 lines' ($cm[0] -eq 'Local LLM draft (needs review): qwen/qwen4-35b-a3b' -and $cm.Count -le 20)
    Check 'batch: wrapper got task, model, BelowNormal priority' (@(Read-Log 'llm.log')[0] -match '^local-queue:log-triage\|qwen/qwen4-35b-a3b\|300\|BelowNormal$')
    Check '#1957: the default model is the data one (models.toml), not a script literal' ((Get-Content -Raw $queue) -notmatch 'qwen3\.6|qwen4' -and (Get-Content -Raw (Join-Path $here '..\..\crates\hideout-workbench\models.toml')) -match 'name = "qwen/qwen4-35b-a3b"')
    Check '#1957: the summary carries the token counts from the usage line' ($out -match '#1 tokens prompt=120 completion=45 reasoning=30')
    Check 'batch: prompt carries the log' ((Get-Content -Raw (Join-Path $tmp 'prompt-job-1.in.txt')) -match 'test b \.\.\. FAILED')
    Check 'batch: ops summary line written' ((Get-Content (Join-Path $env:FOXGLOVE_OPS_DIR 'summary.log')) -match 'local-queue ok')

    # --- long output is cut to 20 lines ---
    Reset-State; $env:LQ_LLM = 'long'
    Set-Issues @((Issue 5 "type: release-notes`nprompt: for 0.2"))
    Run-Queue
    Check 'long output: cut to 20 lines' ((Read-Log 'comment-5.txt').Count -eq 20)
    Check '#1957: a draft over the type max_lines is marked on its first body line, named in the summary, not re-run' ((Read-Log 'comment-5.txt')[1] -eq 'over the line limit: 40 lines (limit 15)' -and $out -match '#5 over the line limit: 40 lines \(limit 15\)' -and (Read-Log 'llm.log').Count -eq 1)
    Reset-State; $env:LQ_LLM = 'wide'
    Set-Issues @((Issue 6 "type: log-triage`ninput: gate.log"))
    Run-Queue
    Check '#1957: one line over max_line_chars marks the draft too (3 lines are inside the count limit)' ((Read-Log 'comment-6.txt')[1] -eq 'over the line limit: 1 lines over 160 characters (longest 200)' -and $out -match '#6 over the line limit: 1 lines over 160 characters' -and (Read-Log 'comment-6.txt') -contains 'short again')
    Reset-State
    Set-Issues @((Issue 7 "type: log-triage`ninput: gate.log"))
    Run-Queue
    Check '#1957: a draft inside both limits is not marked' (@((Read-Log 'comment-7.txt') | Where-Object { $_ -match 'over the line limit' }).Count -eq 0 -and $out -notmatch 'over the line limit')
    Check '#1957: the prompt carries the limits and the copy-exactly rule' ((Get-Content -Raw (Join-Path $tmp 'prompt-job-7.in.txt')) -match 'at most 10 lines, each at most 160 characters, one finding per line, no sub-bullets' -and (Get-Content -Raw (Join-Path $tmp 'prompt-job-7.in.txt')) -match 'never replace \[ \] with \( \)')

    # --- #1958: input: resolves from the shared _logs first, then the repo; refuses absolute, .., links ---
    $lay = Join-Path $tmp 'lay'
    New-Item -ItemType Directory -Force (Join-Path $lay 'worktrees\_logs'), (Join-Path $lay 'worktrees\wt1\tools'), (Join-Path $lay 'main\foxglove') | Out-Null
    Check 'logs dir: a checkout in worktrees\<name> uses worktrees\_logs' ((Get-DefaultLogsDir (Join-Path $lay 'worktrees\wt1')) -eq (Join-Path $lay 'worktrees\_logs'))
    Check 'logs dir: the main checkout beside a worktrees folder finds it' ((Get-DefaultLogsDir (Join-Path $lay 'worktrees\x\y')) -eq (Join-Path $lay 'worktrees\_logs'))
    Check 'logs dir: the checkout itself beside worktrees\_logs (main\foxglove) finds it' ((Get-DefaultLogsDir (Join-Path $lay 'main\foxglove')) -eq (Join-Path $lay 'worktrees\_logs'))
    # the `wt` layout (wt\rel-main): the first folder up the tree with a _logs folder, named worktrees or wt
    $lay2 = Join-Path $tmp 'lay2'
    New-Item -ItemType Directory -Force (Join-Path $lay2 'wt\_logs'), (Join-Path $lay2 'wt\rel-main\tools'), (Join-Path $lay2 'foxglove\tools') | Out-Null
    Check 'logs dir: a checkout in wt\<name> uses wt\_logs' ((Get-DefaultLogsDir (Join-Path $lay2 'wt\rel-main')) -eq (Join-Path $lay2 'wt\_logs'))
    Check 'logs dir: the main checkout beside a wt folder finds wt\_logs' ((Get-DefaultLogsDir (Join-Path $lay2 'foxglove')) -eq (Join-Path $lay2 'wt\_logs'))
    Check 'logs dir: a deeper checkout in the wt layout finds it' ((Get-DefaultLogsDir (Join-Path $lay2 'wt\rel-main\tools')) -eq (Join-Path $lay2 'wt\_logs'))
    $rt = @($sharedLogs, $log)   # _logs first, then another root
    Set-Content (Join-Path $sharedLogs 'only-shared.txt') 'shared'
    Set-Content (Join-Path $sharedLogs 'both.txt') 'from shared'; Set-Content (Join-Path $log 'both.txt') 'from repo'
    Set-Content (Join-Path $log 'only-repo.txt') 'repo'
    New-Item -ItemType Directory -Force (Join-Path $sharedLogs 'sub') | Out-Null; Set-Content (Join-Path $sharedLogs 'sub\deep.txt') 'deep'
    $r = Resolve-JobInput 'only-shared.txt' $rt
    Check 'input: found in _logs' ($r.Path -eq (Join-Path $sharedLogs 'only-shared.txt') -and -not $r.Why)
    Check 'input: _logs wins over the repo root' ((Get-Content -Raw (Resolve-JobInput 'both.txt' $rt).Path) -match 'from shared')
    Check 'input: falls back to the next root' ((Resolve-JobInput 'only-repo.txt' $rt).Path -eq (Join-Path $log 'only-repo.txt'))
    Check 'input: a subfolder path and forward slashes work' ((Resolve-JobInput 'sub/deep.txt' $rt).Path -eq (Join-Path $sharedLogs 'sub\deep.txt'))
    Check 'input: not found says so' ((Resolve-JobInput 'nope.txt' $rt).Why -match 'file not found')
    Check 'input: .. refused' ((Resolve-JobInput '..\gate.log' $rt).Why -match 'refused .*\.\.' -and (Resolve-JobInput 'sub/../../x' $rt).Why -match 'refused')
    Check 'input: absolute refused (drive, UNC, leading slash, drive-relative)' ((@('C:\Windows\win.ini', "$([char]92)$([char]92)fake.test\share\a.txt", '/etc/x', '\x', 'C:x') | ForEach-Object { (Resolve-JobInput $_ $rt).Why } | Where-Object { $_ -match 'refused' }).Count -eq 5)
    Check 'input: a stream colon refused' ((Resolve-JobInput 'gate.log:stream' $rt).Why -match 'refused')
    $outside = Join-Path $tmp 'outside'; New-Item -ItemType Directory -Force $outside | Out-Null; Set-Content (Join-Path $outside 'secret.txt') 'x'
    New-Item -ItemType Junction -Path (Join-Path $sharedLogs 'jn') -Target $outside | Out-Null
    Check 'input: a junction out of _logs refused' ((Resolve-JobInput 'jn\secret.txt' $rt).Why -match 'refused .*link')
    [IO.Directory]::Delete((Join-Path $sharedLogs 'jn'))   # removes the link only, never its target

    # #1957: one leading `_logs/` or `_logs\` is dropped; nothing else
    Check 'input: a leading _logs/ resolves to the same file as without it' ((Resolve-JobInput '_logs/only-shared.txt' $rt).Path -eq (Join-Path $sharedLogs 'only-shared.txt') -and (Resolve-JobInput '_logs\sub\deep.txt' $rt).Path -eq (Join-Path $sharedLogs 'sub\deep.txt'))
    Check 'input: only ONE _logs/ is dropped, and _logsx/ or a later _logs/ is not touched' ((Resolve-JobInput '_logs/_logs/only-shared.txt' $rt).Why -match 'not found' -and (Resolve-JobInput '_logsx/only-shared.txt' $rt).Why -match 'not found' -and (Resolve-JobInput 'sub/_logs/only-shared.txt' $rt).Why -match 'not found')
    Check 'input: _logs/ alone and _logs/.. stay refused or unusable' ((Resolve-JobInput '_logs/' $rt).Why -match 'refused' -and (Resolve-JobInput '_logs/../gate.log' $rt).Why -match 'refused')

    Reset-State
    Set-Issues @((Issue 1 "type: log-triage`ninput: _logs/only-shared.txt"))
    Run-Queue
    Check 'queue: input _logs/only-shared.txt posts like the bare name' ($code -eq 0 -and $out -match 'posted 1, skipped 0' -and (Get-Content -Raw (Join-Path $tmp 'prompt-job-1.in.txt')) -match 'shared')
    Reset-State
    Set-Issues @((Issue 1 "type: log-triage`ninput: only-shared.txt"))
    Push-Location $tmp   # a different cwd than the repo or _logs
    try { Run-Queue } finally { Pop-Location }
    Check 'queue: input from _logs is found from another cwd and posted' ($code -eq 0 -and $out -match 'posted 1, skipped 0' -and (Get-Content -Raw (Join-Path $tmp 'prompt-job-1.in.txt')) -match 'shared')
    Reset-State
    Set-Issues @((Issue 1 "type: log-triage`ninput: sub/../../x"), (Issue 2 "type: log-triage`ninput: C:\Windows\win.ini"), (Issue 3 "type: log-triage`ninput: nope.txt"))
    Run-Queue
    Check 'queue: refused and missing inputs post nothing and say why' ($code -eq 0 -and $out -match 'posted 0, skipped 3' -and $out -match '#1 skipped: input: refused' -and $out -match '#2 skipped: input: refused \(absolute' -and $out -match '#3 skipped: input: file not found' -and -not (Read-Log 'llm.log').Count)

    # --- #1960 review: names Windows treats specially, dot-names, target, 8.3, trailing dot/space ---
    Set-Content (Join-Path $sharedLogs 'plain.txt') 'p'
    foreach ($bad in 'NUL', 'nul.txt', 'com1.log', 'CON', 'con .log', 'aux', 'LPT3.x', 'CONIN$', 'sub/PRN.txt', 'nul .', 'COM1') {
        Check "input: device name '$bad' refused" ((Resolve-JobInput $bad $rt).Why -match 'refused')
    }
    foreach ($bad in 'plain.txt.', 'plain.txt ', 'sub /deep.txt', 'sub./deep.txt', '.git/config', '.env', 'sub/.claude/x.json', '.west', 'target/debug/x.log', 'Target\x.log', 'PLAIN~1.TXT', '.. /x', '..\plain.txt', '..\..\x') {
        Check "input: '$bad' refused" ((Resolve-JobInput $bad $rt).Why -match 'refused')
    }
    Check 'input: a plain name that only starts like a device is allowed (console.log, nullable.txt, com10.log)' ((@('console.log', 'nullable.txt', 'com10.log') | ForEach-Object { (Resolve-JobInput $_ $rt).Why } | Where-Object { $_ -match 'refused' }).Count -eq 0)
    Check 'input: a plain file in _logs is still found' ((Resolve-JobInput 'plain.txt' $rt).Path -eq (Join-Path $sharedLogs 'plain.txt'))

    # --- #1960 review: untrusted text never reaches a summary line or a comment as live markup ---
    Check 'type: LOG-TRIAGE is canonicalised to the allowlist spelling' ((Get-JobSpec ([pscustomobject]@{ number = 9; title = 'x'; body = "type: LOG-Triage`ninput: a.log"; labels = @() })).Type -eq 'log-triage')
    $sp = Get-JobSpec ([pscustomobject]@{ number = 9; title = 'x'; body = 'type: @octo/team see [x](http://fake.test/a) fixes #12'; labels = @() })
    $sr = Get-SkipReason $sp
    Check 'skip: an unknown type is echoed defused (no bare @name, #N or link)' ($sr -match "^unknown type '" -and $sr -notmatch '(?<!`)@octo' -and $sr -notmatch '(?<!`)#12' -and $sr -notmatch '\]\(' -and $sr -match '`@octo/team`')
    $sp = Get-JobSpec ([pscustomobject]@{ number = 9; title = 'x'; body = ('type: ' + ('y' * 500)); labels = @() })
    Check 'skip: a long unknown type is cut' ((Get-SkipReason $sp).Length -lt 100)
    Reset-State
    Set-Issues @((Issue 21 'type: @octo/team and #99 http://fake.test/x'))
    Run-Queue
    Check 'queue: the summary and the comment-ready line carry no bare @name, #N or URL from the type' ($code -eq 0 -and $out -match 'skipped 1' -and $out -notmatch '(?<!`)@octo' -and $out -notmatch '(?<!`)#99' -and $out -notmatch '(?<!`)https?:' -and $out -match 'Local queue skipped #21: unknown type')
    $c = Format-Comment "the log says @alice failed, see #5 and https://fake.test/p [t](x)`nsecond" 'm1'
    Check 'comment: model output is defused, the header is fixed' ($c.StartsWith('Local LLM draft (needs review): m1') -and $c -match '`@alice`' -and $c -match '`#5`' -and $c -notmatch '(?<!`)@alice' -and $c -notmatch '\]\(' -and $c -match 'second')
    $c = Format-Comment ($script:CutMarker + "`n" + ((1..40 | ForEach-Object { "l$_" }) -join "`n")) 'm1'
    Check 'comment: the cut marker is the first body line and survives the 20-line cut' (@($c -split "`n")[1] -eq $script:CutMarker -and @($c -split "`n").Count -eq 20)
    Reset-State
    Set-Issues $oneJob
    Run-Queue
    Check 'comment: a posted draft from a run has no live mention' ($code -eq 0 -and -not ((Get-Content -Raw (Join-Path $tmp 'comment-1.txt')) -match '(?<!`)@\w'))

    # --- #1959: every skipped issue is named with its reason (summary + comment-ready line) ---
    Reset-State
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"), (Issue 12 "intro only, no marker"), (Issue 13 "type: poem`nprompt: x"), (Issue 14 "type: log-triage`ninput: gate.log" @('compute:local-llm', 'needs-claude')), (Issue 15 "type: release-notes"))
    Run-Queue
    Check 'skips: summary names each skipped issue and its reason' ($code -eq 0 -and $out -match 'skipped 4' -and $out -match '#12 skipped: no type: marker' -and $out -match "#13 skipped: unknown type 'poem'" -and $out -match '#14 skipped: labelled needs-claude' -and $out -match '#15 skipped: needs input: or prompt:')
    Check 'skips: a comment-ready line per skipped issue' ($out -match 'Local queue skipped #12: no type: marker\.' -and $out -match 'Local queue skipped #15: ')
    Reset-State; $env:LQ_GAME_AT = '2'   # start check = 1, before job 1 = 2: held before anything runs
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"), (Issue 12 "no marker here"))
    Run-Queue
    Check 'skips: still named when the batch is held; the unreached job is "not run", not skipped' ($code -eq 0 -and $out -match 'held: game running' -and $out -match '#12 skipped: no type: marker' -and $out -match '#1 not run: not ready' -and $out -match 'skipped 1')
    Reset-State; $env:LQ_LLM = 'cap'
    Set-Issues $oneJob
    Run-Queue
    Check '#1957: wrapper exit 6 is reported as thinking used the cap, nothing posted' ($code -eq 1 -and $out -match 'no answer: thinking used the cap' -and $out -match 'failed 1' -and -not ((Read-Log 'gh.log') -match 'comment|edit'))
    Check '#1957: a capped run still reports its token counts' ($out -match '#1 tokens prompt=120 completion=45 reasoning=30')

    # --- game gate: at the start, and between jobs ---
    Reset-State; $env:LQ_GAME_AT = '1'
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"))
    Run-Queue
    Check 'game at start: exit 0, held, no model, no gh write' ($code -eq 0 -and $out -match 'held: game running' -and -not (Read-Log 'llm.log').Count -and -not ((Read-Log 'gh.log') -match 'comment|edit'))
    Reset-State; $env:LQ_GAME_AT = '3'   # start check = 1, before job 1 = 2, before job 2 = 3
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"), (Issue 2 "type: log-triage`ninput: gate.log"))
    Run-Queue
    Check 'game between jobs: first posted, second held' ($code -eq 0 -and $out -match 'held: game running' -and $out -match 'posted 1' -and (Read-Log 'llm.log').Count -eq 1)
    Reset-State; $env:LQ_LLM = 'game'
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"))
    Run-Queue
    Check 'wrapper exit 3: held, exit 0, nothing posted' ($code -eq 0 -and $out -match 'held: game running' -and -not ((Read-Log 'gh.log') -match 'comment'))
    # --- #1994: a measured load is told apart from a game, in plain words; both hold the same way (exit 0, held) ---
    Reset-State; $env:LQ_GAME_AT = '1'; $env:LQ_GAME_SAY = 'busy: GPU 62%'
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"))
    Run-Queue
    Check 'busy at start: held in words that say the PC is busy and not a game, nothing runs' ($code -eq 0 -and $out -match 'held: the PC is busy \(GPU 62%\), no game\. Run this again when the load drops\.' -and $out -notmatch 'game running' -and -not (Read-Log 'llm.log').Count -and -not ((Read-Log 'gh.log') -match 'comment|edit'))
    Reset-State; $env:LQ_GAME_AT = '3'; $env:LQ_GAME_SAY = 'busy: CPU 91%'
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"), (Issue 2 "type: log-triage`ninput: gate.log"))
    Run-Queue
    Check 'busy between jobs (CPU): first posted, second held as busy' ($code -eq 0 -and $out -match 'the PC is busy \(CPU 91%\)' -and $out -match 'posted 1' -and (Read-Log 'llm.log').Count -eq 1)
    Reset-State; $env:LQ_GAME_AT = '1'; $env:LQ_GAME_SAY = 'held: game running (g.exe)'
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"))
    Run-Queue
    Check 'a held line still says game running' ($code -eq 0 -and $out -match 'held: game running\. Close the game' -and $out -notmatch 'busy')
    Remove-Item Env:LQ_GAME_SAY
    Reset-State; $env:LQ_LLM = 'busy'
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"))
    Run-Queue
    Check 'wrapper exit 3 saying busy: held as busy, not as a game' ($code -eq 0 -and $out -match 'the PC is busy \(GPU 62%\)' -and $out -notmatch 'game running' -and -not ((Read-Log 'gh.log') -match 'comment'))


    # --- the hub's gaming fact (slice 2b): `hideout.exe --gaming`, only from an exe that carries the word ---
    $oneJob = @((Issue 1 "type: log-triage`ninput: gate.log"))
    Reset-State; Set-Issues $oneJob
    Run-Queue
    Check 'hub off (0): runs, asked with --gaming only' ($code -eq 0 -and $out -match 'posted 1' -and (Read-Log 'llm.log').Count -eq 1 -and (@(Read-Log 'hub.log') | Where-Object { $_ -notmatch '^--gaming\s*$' }).Count -eq 0 -and (Read-Log 'hub.log').Count -ge 1)
    Reset-State; Set-Issues $oneJob; $env:LQ_HUB_CODE = '3'
    Run-Queue
    Check 'hub on (3): held with the plain sentence, exit 0' ($code -eq 0 -and $out -match "held: .*Paused while you're gaming\. Turn off Gaming mode in the tray menu to continue\.")
    Check 'hub on (3): no model load, no lms, no gh write' (-not (Read-Log 'llm.log').Count -and -not (Read-Log 'lms.log').Count -and -not ((Read-Log 'gh.log') -match 'comment|edit'))
    Check 'hub on (3): the reason does not blame a game' ($out -notmatch 'game running')
    Run-Queue @('-DryRun')
    Check 'hub on (3): dry run says it would hold' ($code -eq 0 -and $out -match 'would hold, Paused while you.re gaming')
    foreach ($c in 5, 2, 4, 1) {
        Reset-State; Set-Issues $oneJob; $env:LQ_HUB_CODE = "$c"
        Run-Queue
        Check "hub $c (cannot tell): fails open, job runs, note says so" ($code -eq 0 -and $out -match 'posted 1' -and $out -match "Couldn't ask the app about Gaming mode" -and $out -notmatch 'code \d' -and $out -notmatch 'hideout\.exe' -and (Read-Log 'llm.log').Count -eq 1)
        Reset-State; Set-Issues $oneJob; $env:LQ_HUB_CODE = "$c"; $env:LQ_GAME_AT = '1'
        Run-Queue
        Check "hub $c + game-check says game: still held by game-check" ($code -eq 0 -and $out -match 'held: game running' -and -not (Read-Log 'llm.log').Count)
    }
    # Exit 6 (contract 1.50): the app is still checking for games, or can't. Unknown: not a hold, said in words, game-check still decides.
    Reset-State; Set-Issues $oneJob; $env:LQ_HUB_CODE = '6'
    Run-Queue
    Check 'hub 6 (still checking): fails open, job runs, the note says the app cannot say yet' ($code -eq 0 -and $out -match 'posted 1' -and $out -match "can't say yet whether a game is running" -and $out -notmatch 'code \d' -and (Read-Log 'llm.log').Count -eq 1)
    Reset-State; Set-Issues $oneJob; $env:LQ_HUB_CODE = '6'; $env:LQ_GAME_AT = '1'
    Run-Queue
    Check 'hub 6 + game-check says game: still held by game-check' ($code -eq 0 -and $out -match 'held: game running' -and -not (Read-Log 'llm.log').Count)
    Reset-State; Set-Issues $oneJob; $env:LQ_HUB_CODE = '3'; $env:LQ_GAME_AT = '1'
    Run-Queue
    Check 'both say gaming: held, reason names both' ($code -eq 0 -and $out -match 'game running' -and $out -match 'Gaming mode in the tray menu' -and -not (Read-Log 'llm.log').Count)
    Reset-State; Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"), (Issue 2 "type: log-triage`ninput: gate.log"))
    $env:LQ_HUB_CODE = '0'; $script:hubExe = Join-Path $stub 'hideout-new.cmd'
    $env:LQ_GAME_AT = '0'
    # between jobs: the hub is asked again before each job (call count grows), so a late turn-on holds the second job.
    Run-Queue
    Check 'between jobs: the hub is asked before each job' ((Read-Log 'hub.log').Count -ge 3 -and $out -match 'posted 2')
    # an older exe (no --gaming in it) is never run
    Reset-State; Set-Issues $oneJob; $script:hubExe = Join-Path $stub 'hideout-old.cmd'; $env:LQ_HUB_CODE = '3'
    Run-Queue
    Check 'older exe: never run, fails open, note says so' ($code -eq 0 -and -not (Read-Log 'hub.log').Count -and $out -match 'posted 1' -and $out -match "Couldn't check whether the app's Gaming mode" -and $out -notmatch 'hideout\.exe|Hideout check' )
    Reset-State; Set-Issues $oneJob; $script:hubExe = Join-Path $stub 'no-such-hideout.exe'
    Run-Queue
    Check 'missing exe: never run, fails open' ($code -eq 0 -and $out -match 'posted 1' -and $out -match "Couldn't check whether the app's Gaming mode" -and $out -notmatch 'hideout\.exe|Hideout check' )
    Check 'probe: finds the word, also across a read boundary' ((Test-ExeKnowsGaming (Join-Path $stub 'hideout-new.cmd')) -and -not (Test-ExeKnowsGaming (Join-Path $stub 'hideout-old.cmd')) -and -not (Test-ExeKnowsGaming (Join-Path $stub 'nothing.exe')))
    $big = Join-Path $tmp 'big.bin'
    $bytes = New-Object byte[] (1048576 * 2); $w = [Text.Encoding]::ASCII.GetBytes('--gaming'); [Array]::Copy($w, 0, $bytes, 1048576 - 3, 8)
    [IO.File]::WriteAllBytes($big, $bytes)
    Check 'probe: word split over the 1 MiB buffer edge is found' (Test-ExeKnowsGaming $big)


    # --- review fixes: a throw, a mid-batch turn-on, a hung exe, the file-name rule ---
    # a file named hideout.exe that holds the word but cannot run: Start-Process throws, the check fails open
    $bad = Join-Path $tmp 'badexe'; New-Item -ItemType Directory $bad | Out-Null
    Set-Content (Join-Path $bad 'hideout.exe') 'not a program --gaming'
    Reset-State; Set-Issues $oneJob; $script:hubExe = Join-Path $bad 'hideout.exe'
    Run-Queue
    Check 'unrunnable exe: fails open, job runs, plain note, no batch crash' ($code -eq 0 -and $out -match 'posted 1' -and $out -match "Couldn't ask the app about Gaming mode" -and (Read-Log 'llm.log').Count -eq 1)
    Reset-State; Set-Issues $oneJob; $script:hubExe = Join-Path $bad 'hideout.exe'; $env:LQ_GAME_AT = '1'
    Run-Queue
    Check 'unrunnable exe + game-check says game: still held, summary written' ($code -eq 0 -and $out -match 'held: game running' -and -not (Read-Log 'llm.log').Count)
    Reset-State; Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"), (Issue 2 "type: log-triage`ninput: gate.log"))
    $script:hubExe = Join-Path $bad 'hideout.exe'; $env:LQ_GAME_AT = '3'
    Run-Queue
    Check 'unrunnable exe between jobs: game-check still holds job 2, clean summary' ($code -eq 0 -and $out -match 'local-queue held: game running' -and $out -match 'posted 1' -and (Read-Log 'llm.log').Count -eq 1)
    # the hub turns on after job 1 (stub: 3rd call = before job 2)
    Reset-State; Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"), (Issue 2 "type: log-triage`ninput: gate.log"))
    $env:LQ_HUB_ON_AT = '3'
    Run-Queue
    Check 'hub turns on after job 1: job 2 held, clean summary' ($code -eq 0 -and $out -match 'local-queue held: ' -and $out -match "Paused while you're gaming" -and $out -match 'posted 1' -and (Read-Log 'llm.log').Count -eq 1 -and (Read-Log 'comment-2.txt').Count -eq 0 -and ((Read-Log 'lms.log') -join ' ') -notmatch 'unload|server|load ')
    # a hung exe: killed at the time limit (HubTimeoutSec 1), fails open, nothing left running
    Reset-State; Set-Issues $oneJob; $env:LQ_HUB_CODE = 'hang'
    $sw = [Diagnostics.Stopwatch]::StartNew()
    Run-Queue @('-HubTimeoutSec', '1')
    $sw.Stop()
    Check 'hung exe: fails open at the limit, job runs, plain note' ($code -eq 0 -and $out -match 'posted 1' -and $out -match "didn't answer in 1 s" -and $sw.Elapsed.TotalSeconds -lt 25)
    Start-Sleep -Milliseconds 500
    Check 'hung exe: the stub process is gone' (-not (Get-CimInstance Win32_Process -Filter "Name='PING.EXE'" | Where-Object { $_.CommandLine -match 'ping -n 31 127\.0\.0\.1' }))
    # file-name rule: outside tests only hideout.exe is run
    Reset-State; Set-Issues $oneJob; $env:LQ_ALLOW_ANY_HIDEOUT_EXE = '0'; $env:LQ_HUB_CODE = '3'
    Run-Queue
    Check 'name rule: a file not named hideout.exe is never run' ($code -eq 0 -and -not (Read-Log 'hub.log').Count -and $out -match 'posted 1' -and $out -match "Couldn't check whether the app's Gaming mode")

    }

    if ($Part -in 0, 2) {
    # --- SD5: the queue is a guest on the shared model server ---
    Check 'static: the queue source never says unload --all' (-not ((Get-Content -Raw $queue) -match "'--all'|unload\s+--all"))
    # pure
    $pre = 'local-queue-77-'
    $O = @{ Id = 'local-queue-77-1'; Key = 'm' }; $W = @{ Id = 'hideout-workbench-9-2'; Key = 'm' }; $R = @{ Id = 'listed-in-record'; Key = 'm' }; $F = @{ Id = 'thicket-job'; Key = 'x' }
    Check 'owner: own prefix, workbench name, record id, foreign' ((Get-LoadOwner $O $pre @()) -eq 'own' -and (Get-LoadOwner $W $pre @()) -eq 'workbench' -and (Get-LoadOwner $R $pre @('LISTED-in-record')) -eq 'workbench' -and (Get-LoadOwner $R $pre @()) -eq 'foreign' -and (Get-LoadOwner $F $pre @()) -eq 'foreign')
    Check 'owner: another queue run (other pid) is foreign, never ours' ((Get-LoadOwner @{ Id = 'local-queue-78-1' } $pre @()) -eq 'foreign')
    $rec0 = @{ Ok = $true; Ids = @() }
    Check 'gate: nothing loaded runs' (-not (Get-JobGate @{ Ok = $true; Items = @() } $rec0 'm' $true $pre).Hold)
    Check 'gate: no reading holds' ((Get-JobGate @{ Ok = $false; Items = @() } $rec0 'm' $true $pre).Hold -match "couldn't tell")
    Check 'gate: a Workbench load holds, wrapper or not' ((Get-JobGate @{ Ok = $true; Items = @($W) } $rec0 'm' $true $pre).Hold -match 'Workbench is using')
    Check 'gate: a recorded id holds' ((Get-JobGate @{ Ok = $true; Items = @($R) } @{ Ok = $true; Ids = @('listed-in-record') } 'm' $true $pre).Hold -match 'Workbench is using')
    Check 'gate: foreign model of the queue model is used as it is' ((Get-JobGate @{ Ok = $true; Items = @(@{ Id = 'mine-by-hand'; Key = 'm' }) } $rec0 'm' $true $pre).UseLoaded -eq 'mine-by-hand')
    Check 'gate: foreign other model runs, nothing to use' ((Get-JobGate @{ Ok = $true; Items = @($F) } $rec0 'm' $true $pre) -and -not (Get-JobGate @{ Ok = $true; Items = @($F) } $rec0 'm' $true $pre).Hold -and -not (Get-JobGate @{ Ok = $true; Items = @($F) } $rec0 'm' $true $pre).UseLoaded)
    Check 'gate: foreign model + old wrapper holds' ((Get-JobGate @{ Ok = $true; Items = @($F) } $rec0 'm' $false $pre).Hold -match 'not updated')
    Check 'gate: foreign model + unreadable record holds' ((Get-JobGate @{ Ok = $true; Items = @($F) } @{ Ok = $false; Ids = @() } 'm' $true $pre).Hold -match "couldn't read")
    $recT = Join-Path $tmp 'rec-unit.json'
    Check 'record: missing file lists none' ((Read-WorkbenchIds $recT).Ok -and (Read-WorkbenchIds $recT).Ids.Count -eq 0)
    Set-Content $recT '{"version":1,"loads":[{"identifier":"hideout-workbench-5-1"},{"identifier":"other-id"}]}'
    Check 'record: identifiers read' ((Read-WorkbenchIds $recT).Ids -contains 'other-id' -and (Read-WorkbenchIds $recT).Ids.Count -eq 2)
    Set-Content $recT '{"version":1,"loads":[]}'
    Check 'record: empty list is fine' ((Read-WorkbenchIds $recT).Ok -and (Read-WorkbenchIds $recT).Ids.Count -eq 0)
    Set-Content $recT 'not json {'
    Check 'record: damaged file is no reading' (-not (Read-WorkbenchIds $recT).Ok)
    Set-Content $recT '{"started":[{"module":"hideout-workbench","service":"lm-studio"}]}'
    Check 'hub record: says it started the server' (Test-HubStartedServer $recT)
    Set-Content $recT '{"started":[{"module":"x","service":"other"}]}'
    Check 'hub record: another service is not the model server' (-not (Test-HubStartedServer $recT))
    Set-Content $recT '{ broken'
    Check 'hub record: unreadable counts as ours-not-to-stop' (Test-HubStartedServer $recT)
    Remove-Item $recT
    Check 'hub record: missing file says nothing started' (-not (Test-HubStartedServer $recT))
    # the lock itself, in this process: a second taker is refused at once, a release frees it
    $lk = Join-Path $tmp 'unit.lock'
    $l1 = Enter-GpuLock $lk 'unit'
    $l2 = Enter-GpuLock $lk 'unit2'
    Check 'lock: first taker has it, second is refused, holder words written' ($l1.Fs -and -not $l2.Fs -and $l2.Why -match 'another job has the GPU \(unit\)' -and (Get-Content -Raw "$lk.holder") -match '"purpose":"unit"')
    Exit-GpuLock $l1
    $l3 = Enter-GpuLock $lk 'unit3'
    Check 'lock: free again after release' ([bool]$l3.Fs)
    Exit-GpuLock $l3

    # the queue holds the lock for the whole job and releases it after; the wrapper is told its own name and that the lock is held
    Reset-State; Set-Issues $oneJob
    Run-Queue
    $env1 = @(Read-Log 'llm-env.log')
    Check 'job: wrapper sees the GPU lock held by the queue (busy), its own identifier and the held word' ($code -eq 0 -and $out -match 'posted 1' -and $env1.Count -eq 1 -and $env1[0] -match '^local-queue-\d+-1\|\d+\|\|busy$')
    $lf = New-Object IO.FileStream($gpu, 'OpenOrCreate', 'ReadWrite', 'ReadWrite'); $freed = $true
    try { $lf.Lock(0, 1); $lf.Unlock(0, 1) } catch { $freed = $false } finally { $lf.Dispose() }
    Check 'job: the lock is released when the batch ends' $freed
    Reset-State
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"), (Issue 2 "type: log-triage`ninput: gate.log"))
    Run-Queue
    $env2 = @(Read-Log 'llm-env.log')
    Check 'two jobs: each its own identifier (-1, -2), lock free between' ($env2.Count -eq 2 -and $env2[0] -match '^local-queue-\d+-1\|' -and $env2[1] -match '^local-queue-\d+-2\|')

    # the lock held by someone else: nothing runs, nothing is loaded, unloaded or stopped, exit 0
    Reset-State; Set-Issues $oneJob; Set-Up '1'
    $held = New-Object IO.FileStream($gpu, 'OpenOrCreate', 'ReadWrite', 'ReadWrite'); $held.Lock(0, 1)
    try { Run-Queue } finally { $held.Unlock(0, 1); $held.Dispose() }
    Check 'lock held elsewhere: batch holds, exit 0, wrapper never runs, no lms call' ($code -eq 0 -and $out -match 'held: Paused: another job has the GPU' -and -not (Read-Log 'llm.log').Count -and -not (Read-Log 'lms.log').Count -and -not (Read-Log 'gh.log' | Where-Object { $_ -match 'comment|edit' }))

    # a Workbench load: held, and not one lms command (no unload, no server stop)
    Reset-State; Set-Issues $oneJob; Set-Up '1'
    Set-Loaded @((Loaded 'hideout-workbench-4242-3' 'qwen/qwen4-35b-a3b'))
    Run-Queue
    $lm = (Read-Log 'lms.log') -join "`n"
    Check 'Workbench load listed: batch holds, wrapper never runs, nothing unloaded or stopped' ($code -eq 0 -and $out -match 'held: Paused: the Workbench is using the local model' -and -not (Read-Log 'llm.log').Count -and $lm -notmatch 'unload|server|load ')
    # same model by the Workbench's record under a name that does not match its pattern
    Reset-State; Set-Issues $oneJob; Set-Up '1'
    Set-Loaded @((Loaded 'adopted-by-wb'))
    Set-Content -Encoding UTF8 $wbRec '{"version":1,"loads":[{"identifier":"adopted-by-wb","model":"qwen3.6-35b-a3b"}]}'
    Run-Queue
    Check 'recorded load: batch holds, nothing touched' ($code -eq 0 -and $out -match 'the Workbench is using' -and -not (Read-Log 'llm.log').Count -and ((Read-Log 'lms.log') -join ' ') -notmatch 'unload')
    # a damaged list from the tool: no reading is never "none loaded"
    Reset-State; Set-Issues $oneJob; Set-Up '1'
    Set-Content (Join-Path $tmp 'ps.json') 'garbage'
    Run-Queue
    Check 'list unreadable: batch holds, wrapper never runs' ($code -eq 0 -and $out -match "couldn't tell what is loaded" -and -not (Read-Log 'llm.log').Count)

    # someone else's load of the queue's own model: used as it is, never unloaded
    Reset-State; Set-Issues $oneJob; Set-Up '1'
    Set-Loaded @((Loaded 'my-hand-load'))
    Run-Queue
    $env3 = @(Read-Log 'llm-env.log')
    Check 'foreign load of the same model: used as is (named to the wrapper), job runs' ($code -eq 0 -and $out -match 'posted 1' -and $env3[0] -match '\|my-hand-load\|')
    Check 'foreign load of the same model: queue never unloads it, never stops the server' (((Read-Log 'lms.log') -join ' ') -notmatch 'unload my-hand-load|unload qwen|server')
    # another model loaded by someone else: not touched, the job runs on its own name
    Reset-State; Set-Issues $oneJob; Set-Up '1'
    Set-Loaded @((Loaded 'thicket-job' 'other/model'))
    Run-Queue
    Check 'foreign other model: job runs on its own identifier, nothing of the other is unloaded' ($code -eq 0 -and $out -match 'posted 1' -and @(Read-Log 'llm-env.log')[0] -match '^local-queue-\d+-1\|\d+\|\|busy$' -and ((Read-Log 'lms.log') -join ' ') -notmatch 'unload thicket-job|--all')
    # a wrapper from before SD5 is not trusted near someone else's model; with nothing loaded it may run
    Reset-State; Set-Issues $oneJob; Set-Up '1'; $script:llmScript = 'llm-old.ps1'
    Set-Loaded @((Loaded 'thicket-job' 'other/model'))
    Run-Queue
    Check 'old wrapper + foreign load: batch holds, wrapper never runs' ($code -eq 0 -and $out -match 'not updated to leave it alone' -and -not (Read-Log 'llm.log').Count)
    Reset-State; Set-Issues $oneJob; Set-Up '1'; $script:llmScript = 'llm-old.ps1'
    Run-Queue
    Check 'old wrapper + nothing loaded: runs' ($code -eq 0 -and $out -match 'posted 1')

    # killed at the cap with someone else's model loaded meanwhile: own identifier only, server left up
    Reset-State; Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log")); $env:LQ_LLM = 'hang-foreign'; Set-Up '0'
    # The kill must land after the wrapper listed the foreign model (ready.txt); a 4 s cap raced a slow PowerShell start under load (#1997).
    # The cap is long next to a start-up, never a wait for it: the kill path is the only way out of this run (the wrapper sleeps 60 s).
    Run-Queue @('-JobTimeoutSec', '20', '-BatchTimeoutSec', '100')
    $lm = (Read-Log 'lms.log') -join "`n"
    Check 'kill with a foreign model loaded: only the own identifier unloaded, no server stop, no --all' ($code -eq 1 -and (Test-Path (Join-Path $tmp 'ready.txt')) -and $out -match 'killed at the 20 s cap' -and $lm -match 'unload local-queue-\d+-1' -and $lm -notmatch 'unload thicket-job|unload other|unload qwen|--all|server stop')
    # killed, server found down, nothing else loaded and the hub says it started the server: not stopped
    Reset-State; Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log")); $env:LQ_LLM = 'hang'
    Set-Content -Encoding UTF8 $hubRec '{"boot":1,"started":[{"module":"hideout-workbench","service":"lm-studio"}]}'
    Run-Queue @('-JobTimeoutSec', '3', '-BatchTimeoutSec', '100')
    $lm = (Read-Log 'lms.log') -join "`n"
    Check 'kill, server the hub started: own unload only, server left to the hub' ($code -eq 1 -and $lm -match 'unload local-queue-\d+-1' -and $lm -notmatch 'server stop')
    # the wrapper stops for a game while someone else's model is loaded: own only
    Reset-State; Set-Issues $oneJob; $env:LQ_LLM = 'game-foreign'; Set-Up '1'
    Run-Queue
    $lm = (Read-Log 'lms.log') -join "`n"
    Check 'game during a job: held, own identifier unloaded, the other model and the server untouched' ($code -eq 0 -and $out -match 'held: game running' -and $lm -match 'unload local-queue-\d+-1' -and $lm -notmatch 'thicket-job|other|--all|server')
    # a job that ends normally while its own load is still listed (a wrapper that forgot): the queue lets that one go, no other
    Reset-State; Set-Issues $oneJob; Set-Up '1'
    Run-Queue
    Check 'normal job, nothing left listed: no unload, no stop' ((((Read-Log 'lms.log') -join ' ') -notmatch 'unload|server') -and $code -eq 0)
    # gaming on at the start: no lock taken, no lms at all (the lock file is still free for the test to take)
    Reset-State; Set-Issues $oneJob; $env:LQ_GAME_AT = '1'; Set-Up '1'
    Run-Queue
    Check 'gaming on: held, no lms call, wrapper never runs' ($code -eq 0 -and $out -match 'held: game running' -and -not (Read-Log 'lms.log').Count -and -not (Read-Log 'llm.log').Count)
    Reset-State
    }

    if ($Part -in 0, 3) {
    # --- review fixes (PR 1802) ---
    # S1: a list whose entries lack the fields we read (a renamed field) is no reading: the batch holds, never "nothing loaded"
    Reset-State; Set-Issues $oneJob; Set-Up '1'
    Set-Content (Join-Path $tmp 'ps.json') '[{"foo":1}]'
    Run-Queue
    Check 'renamed fields in the list: batch holds, wrapper never runs' ($code -eq 0 -and $out -match "couldn't tell what is loaded" -and -not (Read-Log 'llm.log').Count)
    Reset-State; Set-Issues $oneJob; Set-Up '1'
    Set-Loaded @((Loaded 'thicket-job' 'other/model'), @{ name = 'x' })
    Run-Queue
    Check 'one unreadable entry among good ones: no reading, batch holds' ($code -eq 0 -and $out -match "couldn't tell what is loaded" -and -not (Read-Log 'llm.log').Count)
    # S2: the HTTP probe says down but the tool answers and lists a Workbench model: held (the probe is not evidence)
    Reset-State; Set-Issues $oneJob; $env:LQ_SERVER_UP = '0'; Remove-Item (Join-Path $tmp 'ps-fail.flag') -ErrorAction SilentlyContinue
    Set-Loaded @((Loaded 'hideout-workbench-4242-1' 'qwen/qwen4-35b-a3b'))
    Run-Queue
    Check 'probe says down, tool lists a Workbench model: batch holds, wrapper never runs' ($code -eq 0 -and $out -match 'Workbench is using' -and -not (Read-Log 'llm.log').Count)
    # probe up but the tool fails: no reading, held (never "none loaded")
    Reset-State; Set-Issues $oneJob; Set-Up '1'; Set-Content (Join-Path $tmp 'ps-fail.flag') 'x'
    Run-Queue
    Check 'probe up, tool fails: batch holds' ($code -eq 0 -and $out -match "couldn't tell what is loaded" -and -not (Read-Log 'llm.log').Count)
    # server really down (probe down and tool fails): nothing is loaded, the job runs
    Reset-State; Set-Issues $oneJob
    Run-Queue
    Check 'server down (probe and tool agree): the job runs' ($code -eq 0 -and $out -match 'posted 1')
    # the server was up if the tool answered, whatever the probe said: a kill then never stops it
    Reset-State; Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log")); $env:LQ_LLM = 'hang'; $env:LQ_SERVER_UP = '0'; Remove-Item (Join-Path $tmp 'ps-fail.flag') -ErrorAction SilentlyContinue
    Run-Queue @('-JobTimeoutSec', '3', '-BatchTimeoutSec', '100')
    Check 'tool answered, probe missed: server counted up, no server stop after a kill' ($code -eq 1 -and ((Read-Log 'lms.log') -join ' ') -match 'unload local-queue-\d+-1' -and ((Read-Log 'lms.log') -join ' ') -notmatch 'server stop')
    # S4: the lock is free again after every way out
    Reset-State; Set-Issues $oneJob; Set-Up '1'; Set-Loaded @((Loaded 'hideout-workbench-4242-3'))
    Run-Queue
    Check 'lock released after a Workbench hold' ($out -match 'Workbench is using' -and (Test-LockFree))
    Reset-State; Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log")); $env:LQ_LLM = 'hang'
    Run-Queue @('-JobTimeoutSec', '3', '-BatchTimeoutSec', '100')
    Check 'lock released after a kill' ($out -match 'killed at the 3 s cap' -and (Test-LockFree))
    Reset-State; Set-Issues $oneJob; $env:LQ_LLM = 'game'
    Run-Queue
    Check 'lock released after a game exit' ($out -match 'held: game running' -and (Test-LockFree))
    Reset-State; Set-Issues $oneJob; $env:LQ_LLM = 'fail'
    Run-Queue
    Check 'lock released after a wrapper failure' ($code -eq 1 -and (Test-LockFree))
    # S7: the wrapper exits 0 but its own load is still listed: the queue lets that one go, and only that one
    Reset-State; Set-Issues $oneJob; Set-Up '1'; $env:LQ_LLM = 'leave-own'
    Run-Queue
    $lm = (Read-Log 'lms.log') -join "`n"
    Check 'own load left listed after a normal exit: unloaded by its identifier, nothing else' ($code -eq 0 -and $out -match 'posted 1' -and @($lm -split "`n" | Where-Object { $_ -match '^unload ' }).Count -eq 1 -and $lm -match 'unload local-queue-\d+-1' -and $lm -notmatch '--all|server|thicket')
    # S8: the wrapper's own holds (4: lock, 5: Workbench model) hold the batch, exit 0, no failure
    Reset-State; Set-Issues $oneJob; $env:LQ_LLM = 'exit4'
    Run-Queue
    Check 'wrapper exit 4: held with a note, exit 0, not a failure, nothing posted' ($code -eq 0 -and $out -match 'held: Paused: another job has the GPU' -and $out -notmatch 'failed [1-9]' -and -not ((Read-Log 'gh.log') -match 'comment|edit') -and (Test-LockFree))
    Reset-State; Set-Issues $oneJob; $env:LQ_LLM = 'exit5'
    Run-Queue
    Check 'wrapper exit 5: held with a note, exit 0, not a failure, nothing posted' ($code -eq 0 -and $out -match 'held: Paused: the Workbench is using' -and $out -notmatch 'failed [1-9]' -and -not ((Read-Log 'gh.log') -match 'comment|edit'))
    # the wrapper test: a comment that merely names the variable is not a wrapper that carries the rule
    $cmt = Join-Path $tmp 'wrapper-comment.ps1'; Set-Content $cmt '# FOXGLOVE_LLM_IDENTIFIER is coming'
    Check 'old wrapper that only mentions the variable is not trusted' (-not (Test-WrapperOwnsIdentifier $cmt) -and (Test-WrapperOwnsIdentifier (Join-Path $stub 'llm.ps1')))
    Reset-State

    # --- caps ---
    Reset-State
    Set-Issues @(1..4 | ForEach-Object { Issue $_ "type: log-triage`ninput: gate.log" })
    Run-Queue @('-MaxJobs', '2')
    Check 'max jobs: two run' ((Read-Log 'llm.log').Count -eq 2 -and $out -match 'max jobs')
    Reset-State; $env:LQ_LLM = 'hang'
    Set-Issues @((Issue 1 "type: log-triage`ninput: gate.log"))
    Run-Queue @('-JobTimeoutSec', '3', '-BatchTimeoutSec', '100')
    $lms = (Read-Log 'lms.log') -join "`n"
    Check 'job timeout: killed, exit 1, nothing posted' ($code -eq 1 -and $out -match 'killed at the 3 s cap' -and -not ((Read-Log 'gh.log') -match 'comment'))
    Check 'job timeout: only its own identifier unloaded, server stopped' ($lms -match 'unload local-queue-\d+-1' -and $lms -notmatch 'unload qwen3' -and $lms -notmatch '--all' -and $lms -match 'server stop')
    Reset-State; $env:LQ_LLM = 'fail'
    Run-Queue
    Check 'wrapper failure: exit 1, no comment, no label' ($code -eq 1 -and $out -match 'failed 1' -and -not ((Read-Log 'gh.log') -match 'comment|edit'))
    }
}
finally {
    Remove-Item Env:FOXGLOVE_OPS_DIR, Env:LQ_DIR, Env:LQ_GAME_AT, Env:LQ_LLM, Env:LQ_SERVER_UP, Env:LQ_HUB_CODE, Env:LQ_HUB_ON_AT, Env:LQ_ALLOW_ANY_HIDEOUT_EXE, Env:FOXGLOVE_TEST_MODE, Env:FOXGLOVE_GPU_LOCK, Env:LQ_GPU_LOCK -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($fails) { Write-Host "$fails local-queue test(s) failed"; exit 1 }
Write-Host 'all local-queue tests passed'
