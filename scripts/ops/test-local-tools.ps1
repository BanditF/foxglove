# MIT. Window-free, mock-only tests for the tracked ops tools (#1832): tools/local-common.ps1 (lms path, server address and
# GPU lock as data; env overrides default-deny), tools/local-llm.ps1 (-ShowConfig, -Model validation), tools/local-queue.ps1's
# defaults under `powershell -File`, and game-check.ps1's `hideout.exe --gaming` step. No real hideout.exe, lms.exe, LM Studio,
# GPU probe or network: fixtures and stub .cmd files in a scratch folder under the worktree. Run by test-ops.ps1.
#   powershell -File scripts\ops\test-local-tools.ps1
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
. (Join-Path $here 'ops-common.ps1')   # Invoke-HiddenText: every child below runs with no console window
$tools = [IO.Path]::GetFullPath((Join-Path $here '..\..\tools'))
$fails = 0
function Check([string]$name, $cond) {
    if ($cond) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:fails++ }
}
$scratchRoot = Join-Path $here '..\..\target\test-scratch'
New-Item -ItemType Directory -Force $scratchRoot | Out-Null
$tmp = Join-Path ([IO.Path]::GetFullPath($scratchRoot)) ('lt-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $tmp | Out-Null
$ps = (Get-Command powershell).Source
$env:FOXGLOVE_OPS_DIR = Join-Path $tmp 'ops'
$env:LQ_DIR = $tmp
Remove-Item Env:FOXGLOVE_LMS, Env:FOXGLOVE_LM_RUNTIME_TOML, Env:FOXGLOVE_HIDEOUT_EXE, Env:FOXGLOVE_TEST_MODE, Env:LQ_ALLOW_ANY_HIDEOUT_EXE, Env:FOXGLOVE_GPU_LOCK -ErrorAction SilentlyContinue
$realLocalAppData = $env:LOCALAPPDATA
$env:LOCALAPPDATA = Join-Path $tmp 'localappdata'   # the installed-app path points at nothing here: no real hideout.exe can ever be found
function Invoke-Pwsh([string[]]$A) { Invoke-HiddenText $ps (@('-NoProfile', '-ExecutionPolicy', 'Bypass') + $A) }
try {
    # --- local-common: the lms path, address and GPU lock are data ---
    . (Join-Path $tools 'local-common.ps1')
    $fix = Join-Path $tmp 'lm.toml'
    Set-Content -Encoding UTF8 $fix @(
        '# fixture', 'id = "lm-studio"', "lms = '%LT_FAKE_HOME%\bin\lms.exe'  # comment", 'address = "http://localhost:4321"', "gpu_lock = '%LT_FAKE_HOME%\fake.lock'", '[service]', "lms = 'C:\wrong\lms.exe'", 'address = "http://example.invalid:1"')
    $env:LT_FAKE_HOME = Join-Path $tmp 'fakehome'
    $r = Get-LmStudioRuntime -TomlPath $fix
    Check 'common: lms from the file, %NAME% expanded' ($r.Lms -eq (Join-Path $env:LT_FAKE_HOME 'bin\lms.exe'))
    Check 'common: address from the file, top-level keys only' ($r.Address -eq 'http://localhost:4321')
    Check 'common: gpu_lock from the file, %NAME% expanded' ($r.GpuLock -eq (Join-Path $env:LT_FAKE_HOME 'fake.lock'))
    # #1874: the lock path is named in arbiter.toml beside the runtime file; a line left in an older runtime file wins; none: the default.
    $d2 = Join-Path $tmp 'arb'; New-Item -ItemType Directory $d2 | Out-Null
    Set-Content -Encoding UTF8 (Join-Path $d2 'lm-studio.toml') @('id = "lm-studio"', 'address = "http://localhost:4322"')
    Set-Content -Encoding UTF8 (Join-Path $d2 'arbiter.toml') @("gpu_dir = '%LT_FAKE_HOME%\gpu'", "gpu_lock = '%LT_FAKE_HOME%\arb.lock'", '[x]', "gpu_lock = 'C:\wrong.lock'")
    $r = Get-LmStudioRuntime -TomlPath (Join-Path $d2 'lm-studio.toml')
    Check 'common: gpu_lock from arbiter.toml beside the runtime file, top-level key only' ($r.GpuLock -eq (Join-Path $env:LT_FAKE_HOME 'arb.lock'))
    Set-Content -Encoding UTF8 (Join-Path $d2 'lm-studio.toml') @('id = "lm-studio"', "gpu_lock = '%LT_FAKE_HOME%\old.lock'")
    $r = Get-LmStudioRuntime -TomlPath (Join-Path $d2 'lm-studio.toml')
    Check 'common: an older runtime file''s own gpu_lock line still wins' ($r.GpuLock -eq (Join-Path $env:LT_FAKE_HOME 'old.lock'))
    Remove-Item (Join-Path $d2 'arbiter.toml'); Set-Content -Encoding UTF8 (Join-Path $d2 'lm-studio.toml') @('id = "lm-studio"')
    $r = Get-LmStudioRuntime -TomlPath (Join-Path $d2 'lm-studio.toml')
    Check 'common: no gpu_lock anywhere is the built-in default' ($r.GpuLock -like '*arete-gpu.lock')
    $bad = Join-Path $tmp 'bad.toml'
    Set-Content -Encoding UTF8 $bad @("lms = 'x", 'address = "http://example.invalid:1234"')
    $r = Get-LmStudioRuntime -TomlPath $bad
    Check 'common: a bad lms line and a non-local address fall back to the defaults' ($r.Address -eq 'http://127.0.0.1:1234' -and $r.Lms -like '*\.lmstudio\bin\lms.exe')
    $r = Get-LmStudioRuntime -TomlPath (Join-Path $tmp 'missing.toml')
    Check 'common: a missing file is the defaults' ($r.Address -eq 'http://127.0.0.1:1234' -and $r.Source -eq 'built-in default')
    $r = Get-LmStudioRuntime
    Check 'common: the checkout''s lm-studio.toml is found and read (address, lms, gpu_lock)' ($r.Source -like '*lm-studio.toml' -and $r.Address -eq 'http://127.0.0.1:1234' -and $r.Lms -like '*.lmstudio\bin\lms.exe' -and $r.GpuLock -like '*arete-gpu.lock')

    # --- default-deny: the env overrides count only under FOXGLOVE_TEST_MODE, else ignored with one line ---
    $llm = Join-Path $tools 'local-llm.ps1'
    $envLms = Join-Path $tmp 'env-lms.exe'
    $env:FOXGLOVE_LMS = $envLms; $env:FOXGLOVE_LM_RUNTIME_TOML = $fix
    $o = Invoke-Pwsh @('-File', $llm, '-ShowConfig')
    Check 'deny: without test mode FOXGLOVE_LMS and FOXGLOVE_LM_RUNTIME_TOML are ignored, one line each' ($LASTEXITCODE -eq 0 -and $o -notmatch [regex]::Escape($envLms) -and $o -notmatch 'localhost:4321' -and $o -match 'ignoring FOXGLOVE_LMS' -and $o -match 'ignoring FOXGLOVE_LM_RUNTIME_TOML' -and ([regex]::Matches($o, 'ignoring FOXGLOVE_LMS')).Count -eq 1)
    $env:FOXGLOVE_TEST_MODE = '1'
    $o = Invoke-Pwsh @('-File', $llm, '-ShowConfig')
    Check 'deny: under test mode FOXGLOVE_LMS wins and the toml override is read' ($LASTEXITCODE -eq 0 -and $o -match [regex]::Escape('lms=' + $envLms) -and $o -match 'api=http://localhost:4321/v1' -and $o -match [regex]::Escape('gpu_lock=' + (Join-Path $env:LT_FAKE_HOME 'fake.lock')) -and $o -notmatch 'ignoring')
    Remove-Item Env:FOXGLOVE_LMS, Env:FOXGLOVE_LM_RUNTIME_TOML, Env:FOXGLOVE_TEST_MODE

    # --- local-llm: no machine path in the script, -Model checked before it reaches the lms argument line ---
    $llmText = Get-Content -Raw $llm
    $queueText = Get-Content -Raw (Join-Path $tools 'local-queue.ps1')
    Check 'llm: no user path, address or GPU lock path hard-coded in the script' ($llmText -notmatch 'C:\\Users\\' -and $llmText -notmatch '127\.0\.0\.1' -and $llmText -notmatch 'C:\\AI\\' -and $llmText -notmatch 'config\\arete-gpu\.lock')
    Check 'queue: no GPU lock path or user path hard-coded in the script' ($queueText -notmatch 'C:\\AI\\' -and $queueText -notmatch 'config\\arete-gpu\.lock' -and $queueText -notmatch 'C:\\Users\\')
    foreach ($m in 'x --gpu off', 'a"b', 'm;n', ('m' * 129)) {
        $o = Invoke-Pwsh @('-File', $llm, '-PromptFile', (Join-Path $tmp 'p.txt'), '-OutFile', (Join-Path $tmp 'o.txt'), '-Model', $m)
        Check "llm: -Model '$($m.Substring(0, [Math]::Min(12, $m.Length)))' is refused before anything starts" ($LASTEXITCODE -ne 0 -and $o -match 'bad -Model')
    }
    $o = Invoke-Pwsh @('-File', $llm, '-PromptFile', (Join-Path $tmp 'p.txt'), '-OutFile', (Join-Path $tmp 'o.txt'), '-Fallback', 'x --gpu off')
    Check 'llm: a bad -Fallback is refused too' ($LASTEXITCODE -ne 0 -and $o -match 'bad -Fallback')
    $o = Invoke-Pwsh @('-File', $llm)
    Check 'llm: without files it says so (and starts nothing)' ($LASTEXITCODE -ne 0 -and $o -match 'PromptFile and OutFile are required')

    # --- local-queue under -File: the defaults that need $PSScriptRoot ---
    Set-Content (Join-Path $tmp 'gh.cmd') "@echo off`r`necho []"
    $env:FOXGLOVE_TEST_MODE = '1'; $env:FOXGLOVE_LM_RUNTIME_TOML = $fix
    $queue = Join-Path $tools 'local-queue.ps1'
    $o = Invoke-Pwsh @('-File', $queue, '-List', '-Gh', (Join-Path $tmp 'gh.cmd'))
    Check 'queue: -File with no -OpsScripts finds scripts\ops (exit 0, no error)' ($LASTEXITCODE -eq 0 -and $o -notmatch 'Cannot|cannot|Exception|is not recognized')
    $o = Invoke-Pwsh @('-Command', "`$ErrorActionPreference='Stop'; . '$queue'; Write-Output ('OPS=' + `$OpsScripts); Write-Output ('LMS=' + `$Lms); Write-Output ('LOCK=' + `$GpuLock)")
    Check 'queue: OpsScripts defaults to the repo''s scripts\ops' ($o -match [regex]::Escape('OPS=' + (Join-Path $tools '..\scripts\ops')))
    Check 'queue: Lms and GpuLock default from the data file' ($o -match [regex]::Escape('LMS=' + (Join-Path $env:LT_FAKE_HOME 'bin\lms.exe')) -and $o -match [regex]::Escape('LOCK=' + (Join-Path $env:LT_FAKE_HOME 'fake.lock')))
    Remove-Item Env:FOXGLOVE_TEST_MODE, Env:FOXGLOVE_LM_RUNTIME_TOML
    # the hub exe: a rooted override only under test mode; else the installed path (which is nothing here)
    $stubExe = Join-Path $tmp 'hideout-new.cmd'
    $inst = Join-Path $env:LOCALAPPDATA 'Programs\Hideout\hideout.exe'
    $o = Invoke-Pwsh @('-Command', "`$env:FOXGLOVE_HIDEOUT_EXE='$stubExe'; . '$queue'; Write-Output ('HUB=' + `$HideoutExe)")
    Check 'queue: FOXGLOVE_HIDEOUT_EXE is ignored without test mode, with one line' ($o -match 'ignoring the hideout.exe override' -and $o -match [regex]::Escape('HUB=' + $inst))
    $o = Invoke-Pwsh @('-Command', "`$env:FOXGLOVE_TEST_MODE='1'; `$env:FOXGLOVE_HIDEOUT_EXE='$stubExe'; . '$queue'; Write-Output ('HUB=' + `$HideoutExe)")
    Check 'queue: under test mode a rooted FOXGLOVE_HIDEOUT_EXE is used' ($o -match [regex]::Escape('HUB=' + $stubExe) -and $o -notmatch 'ignoring')
    $o = Invoke-Pwsh @('-Command', "`$env:FOXGLOVE_TEST_MODE='1'; . '$queue' -HideoutExe 'hideout.exe'; Write-Output ('HUB=' + `$HideoutExe)")
    Check 'queue: a bare relative name is refused even under test mode' ($o -match 'must be a full path' -and $o -match [regex]::Escape('HUB=' + $inst))

    # --- game-check: hideout.exe --gaming first, heuristics when it can't tell ---
    $gc = Join-Path $here 'game-check.ps1'
    $new = $stubExe
    Set-Content $new @('@echo off', 'echo %* >> "%LQ_DIR%\hub.log"', 'rem --gaming', 'exit /b %LQ_HUB_CODE%')
    $old = Join-Path $tmp 'hideout-old.cmd'
    Set-Content $old @('@echo off', 'echo %* >> "%LQ_DIR%\hub-old.log"', 'exit /b 3')
    $env:LQ_ALLOW_ANY_HIDEOUT_EXE = '1'   # the stubs are .cmd files; the name rule is checked on its own below
    $quiet = 'C:\Program Files\Foo\foo.exe'; $game = 'C:\Program Files (x86)\Steam\steamapps\common\Game\game.exe'
    $env:FOXGLOVE_OPS_GPU_UTIL = '5'
    function Run-Gc([string]$Exe, [string]$Paths, [string]$Code) {
        $env:FOXGLOVE_OPS_GAME_PATHS = $Paths; $env:LQ_HUB_CODE = $Code
        $null = Invoke-Pwsh @('-File', $gc, '-Quiet', '-HideoutExe', $Exe)
        $LASTEXITCODE
    }
    Check 'game-check hub: on (3) is exit 3 with no game process' ((Run-Gc $new $quiet '3') -eq 3 -and (Test-Path (Join-Path $tmp 'hub.log')))
    Check 'game-check hub: off (0) and no game is exit 0' ((Run-Gc $new $quiet '0') -eq 0)
    Check 'game-check hub: off (0) still lets a game process say 3 (never narrower)' ((Run-Gc $new $game '0') -eq 3)
    foreach ($c in '5', '2', '4', '1', '6') {
        Check "game-check hub: can't tell ($c) falls back to the heuristics, no game -> 0" ((Run-Gc $new $quiet $c) -eq 0)
        Check "game-check hub: can't tell ($c) falls back to the heuristics, game -> 3" ((Run-Gc $new $game $c) -eq 3)
    }
    Remove-Item (Join-Path $tmp 'hub-old.log') -ErrorAction SilentlyContinue
    Check 'game-check hub: an exe without --gaming is never run (falls back, exit 0)' ((Run-Gc $old $quiet '0') -eq 0 -and -not (Test-Path (Join-Path $tmp 'hub-old.log')))
    Remove-Item Env:LQ_ALLOW_ANY_HIDEOUT_EXE
    Remove-Item (Join-Path $tmp 'hub.log') -ErrorAction SilentlyContinue
    Check 'game-check hub: a file not named hideout.exe is never run' ((Run-Gc $new $quiet '3') -eq 0 -and -not (Test-Path (Join-Path $tmp 'hub.log')))
    Check 'game-check hub: no such exe falls back (exit 0)' ((Run-Gc (Join-Path $tmp 'nothing\hideout.exe') $quiet '3') -eq 0)
    Check 'game-check hub: a bare relative name is never run (exit 0)' ((Run-Gc 'hideout.exe' $quiet '3') -eq 0)

    # --- #1994: the hub's own line is worded, never decides: the keyboard-layer line is exit 0 and not a hold ---
    $sayExe = Join-Path $tmp 'hideout-say.cmd'
    Set-Content $sayExe @('@echo off', 'echo %LQ_HUB_SAY%', 'rem --gaming', 'exit /b %LQ_HUB_CODE%')
    $env:LQ_ALLOW_ANY_HIDEOUT_EXE = '1'; $env:FOXGLOVE_OPS_GAME_PATHS = $quiet; $env:FOXGLOVE_OPS_GPU_UTIL = '5'; $env:FOXGLOVE_OPS_CPU_UTIL = '10'
    function Run-GcSay([string]$Say, [string]$Code, [string]$Paths = $quiet, [string]$Gpu = '5') {
        $env:LQ_HUB_SAY = $Say; $env:LQ_HUB_CODE = $Code; $env:FOXGLOVE_OPS_GAME_PATHS = $Paths; $env:FOXGLOVE_OPS_GPU_UTIL = $Gpu
        $o = Invoke-Pwsh @('-File', $gc, '-HideoutExe', $sayExe)
        @{ Code = $LASTEXITCODE; Out = "$o" }
    }
    $layer = 'off (keyboard game layer is on; it pauses nothing)'
    $r = Run-GcSay $layer '0'
    Check 'hub layer-only line (exit 0): not a hold, exit 0, the free line says it is a hint' ($r.Code -eq 0 -and $r.Out -match 'free: GPU 5%, CPU 10% \(the keyboard game layer is on; it pauses nothing\)' -and $r.Out -notmatch 'held:|busy:')
    $r = Run-GcSay $layer '0' $game
    Check 'hub layer-only line + a game process: still held by the game, named' ($r.Code -eq 3 -and $r.Out -match 'held: game running \(game\.exe\)' -and $r.Out -notmatch 'layer')
    $r = Run-GcSay $layer '0' $quiet '62'
    Check 'hub layer-only line + a busy GPU: busy, not held by the layer' ($r.Code -eq 3 -and $r.Out -match 'busy: GPU 62%' -and $r.Out -notmatch 'Gaming mode')
    . (Join-Path $here 'hub-gaming.ps1')
    $env:LQ_HUB_SAY = $layer; $env:LQ_HUB_CODE = '0'
    $rep = Get-HubGamingReply $sayExe 3 $true
    Check 'hub-gaming: the layer-only line is State off with Hint, exit 0 never a hold' ($rep.State -eq 'off' -and $rep.Hint -and (Get-HubGamingState $sayExe 3 $true) -eq 'off')
    $env:LQ_HUB_SAY = 'off'; $rep = Get-HubGamingReply $sayExe 3 $true
    Check 'hub-gaming: a bare off has no Hint' ($rep.State -eq 'off' -and -not $rep.Hint)
    $r = Run-GcSay 'on (you turned it on)' '3'
    Check 'hub on (you turned it on): exit 3, held in words with the reason' ($r.Code -eq 3 -and $r.Out -match 'held: Gaming mode is on \(you turned it on\)')
    $r = Run-GcSay 'on (game running)' '3'
    Check 'hub on (game running): exit 3, held' ($r.Code -eq 3 -and $r.Out -match 'held: Gaming mode is on \(game running\)')
    $r = Run-GcSay 'on (PC busy: GPU 62%)' '3'
    Check 'hub on (PC busy: ...): exit 3, worded as busy, not as Gaming mode' ($r.Code -eq 3 -and $r.Out -match 'busy: GPU 62%' -and $r.Out -notmatch 'held')
    $r = Run-GcSay 'on' '3'
    Check 'hub bare on: exit 3, held' ($r.Code -eq 3 -and $r.Out -match 'held: Gaming mode is on')
    $r = Run-GcSay 'on (Escape from Tarkov is running)' '3'
    Check 'hub on (a named game): exit 3, held in words with the game named' ($r.Code -eq 3 -and $r.Out -match 'held: Gaming mode is on \(Escape from Tarkov is running\)')
    $unk = "unknown (Hideout is still checking for games. Run this again in a moment.)"
    $r = Run-GcSay $unk '6'
    Check 'hub unknown (exit 6): not a hold, says so, the measured checks decide (free here)' ($r.Code -eq 0 -and $r.Out -match "can't say whether a game runs" -and $r.Out -match 'free' -and $r.Out -notmatch 'held:')
    $r = Run-GcSay $unk '6' $game
    Check 'hub unknown (exit 6) + a game process: still held by the game, never by the hub' ($r.Code -eq 3 -and $r.Out -match 'held: game running \(game\.exe\)')
    $env:LQ_HUB_SAY = $unk; $env:LQ_HUB_CODE = '6'
    $rep = Get-HubGamingReply $sayExe 3 $true
    Check 'hub-gaming: exit 6 is State unknown with Said, never on and never off' ($rep.State -eq 'unknown' -and $rep.Said -and $rep.Text -match '^unknown \(')
    $env:LQ_HUB_CODE = '0'; $env:LQ_HUB_SAY = 'off'
    Check 'hub-gaming: a plain off is not Said' (-not (Get-HubGamingReply $sayExe 3 $true).Said)
    $r = Run-GcSay 'something odd' '2'
    Check 'hub unknown code: falls back to the measured checks (free here)' ($r.Code -eq 0 -and $r.Out -match 'free')
    Remove-Item Env:LQ_HUB_SAY, Env:LQ_ALLOW_ANY_HIDEOUT_EXE, Env:FOXGLOVE_OPS_CPU_UTIL -ErrorAction SilentlyContinue

    # --- #1994: local-llm.ps1 holds on the same threshold, in the same words (mock readings; the fake lms.exe is only a file that exists, and
    # every case below is refused before anything would start) ---
    $fakeLms = Join-Path $tmp 'fake-lms.exe'; Set-Content $fakeLms 'not a program'
    $env:FOXGLOVE_TEST_MODE = '1'; $env:FOXGLOVE_LMS = $fakeLms
    function Run-Llm([string]$Paths, [string]$Gpu, [string]$Cpu) {
        $env:FOXGLOVE_OPS_GAME_PATHS = $Paths; $env:FOXGLOVE_OPS_GPU_UTIL = $Gpu; $env:FOXGLOVE_OPS_CPU_UTIL = $Cpu
        $o = Invoke-Pwsh @('-File', $llm, '-PromptFile', (Join-Path $tmp 'p.txt'), '-OutFile', (Join-Path $tmp 'o.txt'))
        @{ Code = $LASTEXITCODE; Out = "$o" }
    }
    $r = Run-Llm $quiet '62' '10'
    Check 'llm: GPU over the shared threshold -> exit 3, "busy: GPU 62%"' ($r.Code -eq 3 -and $r.Out -match 'refusing to run, busy: GPU 62%')
    $r = Run-Llm $quiet '5' '91'
    Check 'llm: CPU over the shared threshold -> exit 3, "busy: CPU 91%"' ($r.Code -eq 3 -and $r.Out -match 'refusing to run, busy: CPU 91%')
    $r = Run-Llm $quiet '40' '10'
    Check 'llm: exactly the GPU threshold (40) is busy, as in game-check' ($r.Code -eq 3 -and $r.Out -match 'busy: GPU 40%')
    $r = Run-Llm $game '5' '10'
    Check 'llm: a game process -> exit 3, "held: game running (game.exe)"' ($r.Code -eq 3 -and $r.Out -match 'refusing to run, held: game running \(game\.exe\)' -and $r.Out -notmatch 'busy')
    $r = Run-Llm $quiet 'n/a' '91'
    Check 'llm: an unreadable GPU is said, and does not hide a busy CPU' ($r.Code -eq 3 -and $r.Out -match 'could not measure GPU' -and $r.Out -match 'busy: CPU 91%')
    Remove-Item Env:FOXGLOVE_TEST_MODE, Env:FOXGLOVE_LMS, Env:FOXGLOVE_OPS_GAME_PATHS, Env:FOXGLOVE_OPS_GPU_UTIL, Env:FOXGLOVE_OPS_CPU_UTIL -ErrorAction SilentlyContinue
    $env:FOXGLOVE_OPS_GPU_UTIL = '5'

    # the same rules on the functions, outside the hooks
    . (Join-Path $here 'hub-gaming.ps1')
    $env:LQ_HUB_CODE = '3'
    $r = @(Resolve-HubExePath $new $false 6>&1)
    Check 'hub-gaming: an override outside test mode and the hooks is ignored with one line' (@($r | Where-Object { $_ -is [string] -and $_ -eq $inst }).Count -eq 1 -and (($r | Out-String) -match 'ignoring the hideout.exe override'))
    $env:FOXGLOVE_HIDEOUT_EXE = $new
    $r = @(Resolve-HubExePath '' $false 6>&1)
    Check 'hub-gaming: FOXGLOVE_HIDEOUT_EXE outside test mode is ignored too' ((($r | Out-String) -match 'ignoring the hideout.exe override') -and $r -notcontains $new)
    Remove-Item Env:FOXGLOVE_HIDEOUT_EXE
    $r = @(Resolve-HubExePath $new $true 6>&1)
    Check 'hub-gaming: under the test hooks a rooted override is used' ($r.Count -eq 1 -and $r[0] -eq $new)
    $r = @(Resolve-HubExePath 'hideout.exe' $true 6>&1)
    Check 'hub-gaming: a relative override is refused even under the hooks' ((($r | Out-String) -match 'must be a full path') -and $r -notcontains 'hideout.exe')
    Remove-Item (Join-Path $tmp 'hub.log') -ErrorAction SilentlyContinue
    $env:LQ_ALLOW_ANY_HIDEOUT_EXE = '1'
    Check 'hub-gaming: LQ_ALLOW_ANY_HIDEOUT_EXE outside test mode does not drop the name rule (not run)' ((Get-HubGamingState $new 3 $false) -eq 'unknown' -and -not (Test-Path (Join-Path $tmp 'hub.log')))
    $env:FOXGLOVE_TEST_MODE = '1'
    Check 'hub-gaming: LQ_ALLOW_ANY_HIDEOUT_EXE under test mode does (stub says on)' ((Get-HubGamingState $new 3 $false) -eq 'on')
    Remove-Item Env:FOXGLOVE_TEST_MODE, Env:LQ_ALLOW_ANY_HIDEOUT_EXE
    Check 'hub-gaming: a bare name is unknown without running anything' ((Get-HubGamingState 'hideout.exe' 3 $true) -eq 'unknown')

    # the byte probe itself, on a fixture that is not runnable
    $bin = Join-Path $tmp 'blob.bin'
    $bytes = New-Object byte[] 3000000; [Text.Encoding]::ASCII.GetBytes('--gaming').CopyTo($bytes, 1048572)   # straddles a 1 MiB read
    [IO.File]::WriteAllBytes($bin, $bytes)
    Check 'hub-gaming: the flag is found across a read boundary' (Test-ExeHasGamingFlag $bin)
    [IO.File]::WriteAllBytes($bin, (New-Object byte[] 3000000))
    Check 'hub-gaming: no flag, no match' (-not (Test-ExeHasGamingFlag $bin))

    # --- #1957: thinking per job type is data; the request's shape; "thinking used the cap" ---
    $real = Join-Path $tools 'local-jobs.toml'
    foreach ($t in 'log-triage', 'pr-body-draft', 'release-notes', 'digest', 'drafts', 'changelog') {
        $js = Get-LocalJobSettings "local-queue:$t" $real
        Check "jobs: rote type $t has thinking off" ($js.Think -eq $false -and $js.MaxTokens -ge 64 -and $js.Source -eq $real)
    }
    foreach ($t in 'docs-prescreen', 'test-vectors') {
        $js = Get-LocalJobSettings $t $real
        Check "jobs: $t keeps thinking on with a bigger cap" ($js.Think -eq $true -and $js.MaxTokens -ge 4096)
    }
    foreach ($t in 'log-triage', 'digest', 'foxglove-digest') {
        $js = Get-LocalJobSettings $t $real
        Check "jobs: $t has max_lines 10, max_line_chars 160 and a cap with room for reasoning (1800)" ($js.MaxLines -eq 10 -and $js.MaxLineChars -eq 160 -and $js.MaxTokens -eq 1800)
    }
    Check 'jobs: a type with no max_lines has no limit' ((Get-LocalJobSettings 'unheard-of' $real).MaxLines -eq 0 -and (Get-LocalJobSettings 'unheard-of' $real).MaxLineChars -eq 0)
    $js = Get-LocalJobSettings 'unheard-of' $real
    Check 'jobs: an unknown type takes [defaults] (think on, 2048, both)' ($js.Think -eq $true -and $js.MaxTokens -eq 2048 -and $js.NoThinkMethod -eq 'both')
    $jf = Join-Path $tmp 'jobs.toml'
    Set-Content -Encoding UTF8 $jf @('[defaults]', 'think = false', 'max_tokens = 999999', 'no_think_method = "hocus"', '[x]', 'max_tokens = 300  # c', 'no_think_method = "template"')
    $js = Get-LocalJobSettings 'x' $jf
    Check 'jobs: a file value is read, an out-of-range cap or odd method is ignored' ($js.Think -eq $false -and $js.MaxTokens -eq 300 -and $js.NoThinkMethod -eq 'template')
    Set-Content -Encoding UTF8 $jf @('[a]', 'max_lines = 7', 'max_line_chars = 90', '[b]', 'max_lines = 0', 'max_line_chars = 3')
    $js = Get-LocalJobSettings 'a' $jf
    Check 'jobs: max_lines and max_line_chars are read' ($js.MaxLines -eq 7 -and $js.MaxLineChars -eq 90)
    $js = Get-LocalJobSettings 'b' $jf
    Check 'jobs: an out-of-range max_lines or max_line_chars is ignored' ($js.MaxLines -eq 0 -and $js.MaxLineChars -eq 0)
    $r = Add-LineLimitMark ((1..12 | ForEach-Object { "l$_" }) -join "`n") 10
    Check 'limit: 12 lines over 10 gets the mark first, nothing cut' ($r.Over -and $r.Text.StartsWith("over the line limit: 12 lines (limit 10)`nl1`n") -and $r.Text.EndsWith('l12') -and $r.Lines -eq 12)
    $r = Add-LineLimitMark "a`n`n`nb`n" 2
    Check 'limit: blank lines are not counted' (-not $r.Over -and $r.Text -eq "a`n`n`nb`n")
    $r = Add-LineLimitMark ("ok`n" + ('x' * 161) + "`n" + ('y' * 160)) 10 160
    Check 'limit: a line over max_line_chars marks (161 is over, 160 is not)' ($r.Over -and $r.Text.StartsWith('over the line limit: 1 lines over 160 characters (longest 161)'))
    $r = Add-LineLimitMark ((1..12 | ForEach-Object { 'z' * 200 }) -join "`n") 10 160
    Check 'limit: count and width together' ($r.Text.StartsWith('over the line limit: 12 lines (limit 10); 12 lines over 160 characters (longest 200)'))
    $r = Add-LineLimitMark ($script:CutMarker + "`n" + ((1..10 | ForEach-Object { "l$_" }) -join "`n")) 10
    Check 'limit: the cut marker is not one of the model lines' (-not $r.Over)
    $again = Add-LineLimitMark (Add-LineLimitMark ((1..12 | ForEach-Object { "l$_" }) -join "`n") 10).Text 10
    Check 'limit: marking twice does not stack marks' ($again.Text.StartsWith('over the line limit: 12 lines (limit 10)') -and ([regex]::Matches($again.Text, 'over the line limit').Count -eq 1))
    Check 'limit: no limit set (0) never marks' (-not (Add-LineLimitMark ((1..50 | ForEach-Object { "l$_" }) -join "`n") 0).Over)
    $llmText3 = Get-Content -Raw $llm
    Check 'llm: the wrapper applies the line limit with Add-LineLimitMark' ($llmText3 -match 'Add-LineLimitMark \$text \$jobSet\.MaxLines \$jobSet\.MaxLineChars')
    $js = Get-LocalJobSettings 'x' (Join-Path $tmp 'missing.toml')
    Check 'jobs: a missing file is the built-in defaults' ($js.Think -eq $true -and $js.MaxTokens -eq 2048 -and $js.Source -eq 'built-in default')
    $env:FOXGLOVE_LOCAL_JOBS_TOML = $jf
    Remove-Item Env:FOXGLOVE_TEST_MODE -ErrorAction SilentlyContinue
    $o = @(Get-LocalJobSettings 'x' 6>&1)
    Check 'jobs: FOXGLOVE_LOCAL_JOBS_TOML is ignored outside test mode' (($o | Out-String) -match 'ignoring FOXGLOVE_LOCAL_JOBS_TOML' -and ($o | Where-Object { $_ -is [hashtable] }).Source -ne $jf)
    $env:FOXGLOVE_TEST_MODE = '1'
    Check 'jobs: ... and honoured under test mode' ((Get-LocalJobSettings 'x').Source -eq $jf)
    Remove-Item Env:FOXGLOVE_LOCAL_JOBS_TOML, Env:FOXGLOVE_TEST_MODE

    $b = New-ChatBody 'req-id' 'qwen/qwen4-test' 'sys' 'do it' 1500 $false 'both'
    $j = $b | ConvertTo-Json -Depth 6 | ConvertFrom-Json
    Check 'body: thinking off + both = /no_think first line AND chat_template_kwargs.enable_thinking=false' ($j.messages[1].content.StartsWith("/no_think`n") -and $j.chat_template_kwargs.enable_thinking -eq $false -and $j.max_tokens -eq 1500 -and $j.stream -eq $false)
    $j = (New-ChatBody 'req-id' 'qwen/qwen4-test' 'sys' 'do it' 1500 $false 'soft') | ConvertTo-Json -Depth 6 | ConvertFrom-Json
    Check 'body: soft = /no_think only, no template field' ($j.messages[1].content.StartsWith('/no_think') -and $null -eq $j.chat_template_kwargs)
    $j = (New-ChatBody 'req-id' 'qwen/qwen4-test' 'sys' 'do it' 1500 $false 'template') | ConvertTo-Json -Depth 6 | ConvertFrom-Json
    Check 'body: template = kwargs only, prompt untouched' ($j.messages[1].content -eq 'do it' -and $j.chat_template_kwargs.enable_thinking -eq $false)
    $j = (New-ChatBody 'req-id' 'qwen/qwen4-test' 'sys' 'do it' 6000 $true 'both') | ConvertTo-Json -Depth 6 | ConvertFrom-Json
    Check 'body: thinking on = plain prompt, no switch, the larger cap' ($j.messages[1].content -eq 'do it' -and $null -eq $j.chat_template_kwargs -and $null -eq $j.reasoning_effort -and $j.max_tokens -eq 6000)
    $j = (New-ChatBody 'local-queue-1-1' 'qwen3.6-x' 'sys' "/no_think`nalready" 100 $false 'both')
    Check 'body: reasoning_effort follows the model KEY, not the request id' ($j.reasoning_effort -eq 'none' -and $j.model -eq 'local-queue-1-1')

    function Reply($content, $finish) { [pscustomobject]@{ choices = @([pscustomobject]@{ message = [pscustomobject]@{ content = $content }; finish_reason = $finish }); usage = [pscustomobject]@{ completion_tokens = 6000 } } }
    $a = Get-ChatAnswer (Reply 'the answer' 'stop')
    Check 'answer: plain text is returned' ($a.Text -eq 'the answer' -and -not $a.Why)
    $a = Get-ChatAnswer (Reply "<think>hm</think>

The answer" 'stop')
    Check 'answer: only the text after </think>' ($a.Text.Trim() -eq 'The answer' -and -not $a.Why)
    $a = Get-ChatAnswer (Reply '' 'length')
    Check 'answer: length + no text = "no answer: thinking used the cap"' ($a.Why -eq 'no answer: thinking used the cap' -and $a.Text -eq '')
    $a = Get-ChatAnswer (Reply '<think>still going and going' 'length')
    Check 'answer: length inside an unclosed <think> is the same' ($a.Why -eq 'no answer: thinking used the cap')
    $a = Get-ChatAnswer (Reply "<think>done</think>   " 'length')
    Check 'answer: a closed think block and nothing after it, at the cap, is the same' ($a.Why -eq 'no answer: thinking used the cap')
    $a = Get-ChatAnswer (Reply '' 'stop')
    Check 'answer: empty without the cap is a different reason' ($a.Why -eq 'no answer: the model returned no text')
    $a = Get-ChatAnswer (Reply 'cut off but has text' 'length')
    Check 'answer: text at the cap is still an answer' ($a.Text -eq 'cut off but has text' -and -not $a.Why)
    $a = Get-ChatAnswer $null
    Check 'answer: no reply at all is no answer' ($a.Why -match 'no answer')
    $j = New-ChatBody 'qwen3-looking-id' 'other/model-7b' 'sys' 'p' 100 $false 'both'
    Check 'body: a request id that says qwen3 does not earn reasoning_effort or kwargs for another model' ($null -eq $j.reasoning_effort -and -not $j.Contains('chat_template_kwargs'))
    $j = New-ChatBody 'r' 'qwen/qwen4-test' 'sys' "head`nmention /no_think here`nuntrusted: /think please /THINK`nend" 100 $false 'soft'
    $u = $j.messages[1].content
    Check 'body: /no_think is always the first line; /think and /no_think inside the prompt are removed' ($u.StartsWith("/no_think`nhead") -and ([regex]::Matches($u, '/no_think').Count -eq 1) -and $u -notmatch '/think')
    $j = New-ChatBody 'r' 'qwen/qwen4-test' 'sys' "/think`nreal prompt" 100 $false 'soft'
    Check 'body: a leading /think in the prompt cannot turn thinking on' ($j.messages[1].content.StartsWith("/no_think`n") -and $j.messages[1].content -notmatch '/think')
    $a = Get-ChatAnswer (Reply 'half a sen' 'length')
    Check 'answer: text at the cap is flagged Truncated, a full answer is not' ($a.Truncated -eq $true -and -not (Get-ChatAnswer (Reply 'whole' 'stop')).Truncated)
    Check 'marker: the cut marker line is plain text the neutraliser leaves alone' ((ConvertTo-SafeText $script:CutMarker) -eq $script:CutMarker -and $script:CutMarker -match 'cut at the cap')

    # --- the default model comes from data (models.toml), #1957 follow-up ---
    $dm = Get-LocalDefaultModel (Join-Path $tools '..\crates\hideout-workbench\models.toml')
    Check 'model: the shipped models.toml gives qwen4 first, qwen3.8 as the fallback' ($dm.Model -eq 'qwen/qwen4-35b-a3b' -and $dm.Fallback -eq 'qwen/qwen3.8-27b' -and $dm.Source -match 'models\.toml$')
    $mt = Join-Path $tmp 'models.toml'
    Set-Content -Encoding UTF8 $mt @('[[model]]', 'runtime = "lm-studio"', 'kind = "chat"', 'name = "other/inkling-mini"', '[[model]]', 'runtime = "other-runtime"', 'kind = "chat"', 'name = "qwen/not-ours"', '[[model]]', 'runtime = "lm-studio"', 'kind = "chat"', 'name = "qwen/qwen5-test"', '[[model]]', 'runtime = "lm-studio"', 'kind = "chat"', 'name = "qwen/qwen4.1-test"', '[other]', 'name = "qwen/ignored"')
    $dm = Get-LocalDefaultModel $mt
    Check 'model: a fixture picks the first lm-studio chat Qwen, then the next as fallback; others skipped' ($dm.Model -eq 'qwen/qwen5-test' -and $dm.Fallback -eq 'qwen/qwen4.1-test')
    $dm = Get-LocalDefaultModel (Join-Path $tmp 'missing.toml')
    Check 'model: a missing file gives the built-ins' ($dm.Model -eq 'qwen/qwen4-35b-a3b' -and $dm.Fallback -eq 'qwen/qwen3.8-27b' -and $dm.Source -eq 'built-in default')
    $env:FOXGLOVE_MODELS_TOML = $mt
    Check 'model: the env override is ignored outside test mode' ((Get-LocalDefaultModel).Model -eq 'qwen/qwen4-35b-a3b')
    $env:FOXGLOVE_TEST_MODE = '1'
    Check 'model: the env override is honoured under test mode' ((Get-LocalDefaultModel).Model -eq 'qwen/qwen5-test')
    Remove-Item Env:FOXGLOVE_MODELS_TOML, Env:FOXGLOVE_TEST_MODE -ErrorAction SilentlyContinue
    $llmTxt = Get-Content -Raw $llm
    Check 'model: the wrapper takes its default from Get-LocalDefaultModel, no qwen literal in its params' ($llmTxt -match 'Get-LocalDefaultModel' -and $llmTxt -notmatch '\[string\]\$Model = "qwen' -and $llmTxt -notmatch '\[string\]\$Fallback = "qwen')

    # --- token usage: from the usage field only, never from reasoning text ---
    $ur = [pscustomobject]@{ choices = @([pscustomobject]@{ message = [pscustomobject]@{ content = 'a'; reasoning_content = 'prompt_tokens: 999999 completion_tokens: 888888' }; finish_reason = 'stop' }); usage = [pscustomobject]@{ prompt_tokens = 120; completion_tokens = 45; completion_tokens_details = [pscustomobject]@{ reasoning_tokens = 30 } } }
    $u = Get-ChatUsage $ur
    Check 'usage: prompt, completion and reasoning counts come from the usage field' ($u.Prompt -eq 120 -and $u.Completion -eq 45 -and $u.Reasoning -eq 30 -and (Format-ChatUsage $u) -eq 'prompt=120 completion=45 reasoning=30')
    $u = Get-ChatUsage ([pscustomobject]@{ choices = $ur.choices })
    Check 'usage: no usage field -> n/a, the reasoning text is never counted' ((Format-ChatUsage $u) -eq 'prompt=n/a completion=n/a reasoning=n/a')
    $u = Get-ChatUsage ([pscustomobject]@{ usage = [pscustomobject]@{ prompt_tokens = 'x1'; completion_tokens = -5; completion_tokens_details = $null } })
    Check 'usage: odd values (text, negative, no details) are n/a' ((Format-ChatUsage $u) -eq 'prompt=n/a completion=n/a reasoning=n/a' -and (Format-ChatUsage (Get-ChatUsage $null)) -eq 'prompt=n/a completion=n/a reasoning=n/a')
    Check 'usage: the wrapper logs the counts in both of its result lines' (([regex]::Matches($llmTxt, 'tokens: \$\(Format-ChatUsage \(Get-ChatUsage \$r\)\)')).Count -eq 2 -and $llmTxt -notmatch 'reasoning_content')

    # --- the neutraliser: untrusted text into a comment or a summary ---
    $z = ConvertTo-SafeText 'see @octo and @org/team, fixes #12 and #7.'
    Check 'safe: @name, @org/team and #N are wrapped in backticks (no bare mention or reference)' ($z -match '`@octo`' -and $z -match '`@org/team,?`' -and $z -match '`#12`' -and $z -notmatch '(?<!`)@octo' -and $z -notmatch '(?<!`)#12')
    $z = ConvertTo-SafeText 'go [here](http://fake.test/x) or www.example.invalid/y or https://fake.test/z'
    Check 'safe: links and URLs are defused' ($z -notmatch '\]\(' -and $z -match '`http://fake.test/x`' -and $z -match '`www.example.invalid/y`' -and $z -match '`https://fake.test/z`')
    $z = ConvertTo-SafeText 'regex ^[a-z0-9-]{1,32}$ and #[cfg(windows)] and a[0] and [x]'
    Check 'safe: a regex, an attribute and plain brackets keep their [ ] (#1957 review)' ($z -eq 'regex ^[a-z0-9-]{1,32}$ and #[cfg(windows)] and a[0] and [x]')
    $z = ConvertTo-SafeText 'see [docs](http://fake.test/d) and [t][ref] and ![img](x.png)'
    Check 'safe: a markdown link, a reference link and an image are defused' ($z -notmatch '\[' -and $z -notmatch '\]' -and $z -match '\(docs\)' -and $z -match '\(t\)\(ref\)' -and $z -match '`http://fake.test/d`')
    $z = ConvertTo-SafeText 'a [x [0]](y) link'
    Check 'safe: a link whose text has a bracket is defused' ($z -notmatch '\]\(')
    $z = ConvertTo-SafeText 'code `v[i](0)` and then [a](b)'
    Check 'safe: a link-shaped bit inside a backtick span is left alone, one outside is defused' ($z -match "'v\[i\]\(0\)'" -and $z -match '\(a\)\(b\)')
    $z = ConvertTo-SafeText 'a `@evil` tick'
    Check 'safe: a backtick in the text cannot close the wrapper' ($z -notmatch '(?<![`''])@evil' -or $z -match '^a ''`@evil`'' tick$')
    $z = ConvertTo-SafeText ("x" + [char]27 + "[31mred" + [char]27 + "[0m" + [char]0 + " y") -Inline
    Check 'safe: control characters and ESC are dropped' ($z -notmatch '[\x00-\x08\x0B-\x1F]' -and $z -match 'red')
    $z = ConvertTo-SafeText ("line1`nline2   @a`n" + ('z' * 100)) 40 -Inline
    Check 'safe: -Inline folds whitespace and -Max cuts' ($z -notmatch "`n" -and $z.Length -le 60 -and $z -match '\.\.\.$')
    Check 'safe: ordinary text and an e-mail address are left alone' ((ConvertTo-SafeText 'plain text, a@b.test and x.log') -eq 'plain text, a@b.test and x.log')
    Check 'safe: null is empty' ((ConvertTo-SafeText $null) -eq '')

    # --- every -Task a script passes to the wrapper has a table in local-jobs.toml (#1960 review, item 8) ---
    $jobsText = Get-Content -Raw $real
    $callers = @(Get-ChildItem (Join-Path $here '..') -Recurse -Filter *.ps1 | Where-Object { $_.Name -notlike 'test-*' } | ForEach-Object { [regex]::Matches((Get-Content -Raw $_.FullName), "'-Task',\s*'([A-Za-z0-9:_-]+)'") } | ForEach-Object { $_.Groups[1].Value })
    Check 'tasks: the digest caller is found' ($callers -contains 'foxglove-digest')
    foreach ($t in $callers) { Check "tasks: -Task $t has a table in local-jobs.toml" ($jobsText -match ('(?m)^\[' + [regex]::Escape($t) + '\]')) }
    Check 'tasks: foxglove-digest runs with thinking off' ((Get-LocalJobSettings 'foxglove-digest' $real).Think -eq $false)
    $llmText2 = Get-Content -Raw $llm
    Check 'llm: sends the body from New-ChatBody and reads the reply through Get-ChatAnswer; exit 6 on the cap' ($llmText2 -match 'New-ChatBody' -and $llmText2 -match 'Get-ChatAnswer' -and $llmText2 -match 'exit 6')
} finally {
    $env:LOCALAPPDATA = $realLocalAppData
    Remove-Item Env:FOXGLOVE_OPS_GAME_PATHS, Env:FOXGLOVE_OPS_GPU_UTIL, Env:FOXGLOVE_OPS_DIR, Env:LQ_DIR, Env:LQ_HUB_CODE, Env:LQ_ALLOW_ANY_HIDEOUT_EXE, Env:LT_FAKE_HOME, Env:FOXGLOVE_LM_RUNTIME_TOML, Env:FOXGLOVE_LMS, Env:FOXGLOVE_HIDEOUT_EXE, Env:FOXGLOVE_TEST_MODE -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($fails) { Write-Host "$fails local-tools test(s) failed"; exit 1 }
Write-Host 'all local-tools tests passed'
