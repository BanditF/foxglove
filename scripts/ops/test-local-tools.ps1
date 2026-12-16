# MIT. Window-free, mock-only tests for the tracked ops tools (#1832): tools/local-common.ps1 (lms path and
# server address as data), tools/local-llm.ps1 -ShowConfig, tools/local-queue.ps1's defaults under `powershell -File`,
# and game-check.ps1's `hideout.exe --gaming` step. No real hideout.exe, lms.exe, LM Studio, GPU probe or network:
# fixtures and stub .cmd files in a scratch folder under the worktree. Run by test-ops.ps1 (and so by check.ps1).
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
Remove-Item Env:FOXGLOVE_LMS, Env:FOXGLOVE_LM_RUNTIME_TOML, Env:FOXGLOVE_HIDEOUT_EXE -ErrorAction SilentlyContinue
try {
    # --- local-common: the lms path and address are data ---
    . (Join-Path $tools 'local-common.ps1')
    $fix = Join-Path $tmp 'lm.toml'
    Set-Content -Encoding UTF8 $fix @(
        '# fixture', 'id = "lm-studio"', "lms = '%LT_FAKE_HOME%\bin\lms.exe'  # comment", 'address = "http://localhost:4321"', '[service]', "lms = 'C:\wrong\lms.exe'", 'address = "http://example.invalid:1"')
    $env:LT_FAKE_HOME = Join-Path $tmp 'fakehome'
    $r = Get-LmStudioRuntime -TomlPath $fix
    Check 'common: lms from the file, %NAME% expanded' ($r.Lms -eq (Join-Path $env:LT_FAKE_HOME 'bin\lms.exe'))
    Check 'common: address from the file, top-level keys only' ($r.Address -eq 'http://localhost:4321')
    $env:FOXGLOVE_LMS = Join-Path $tmp 'env-lms.exe'
    Check 'common: env FOXGLOVE_LMS beats the file' ((Get-LmStudioRuntime -TomlPath $fix).Lms -eq $env:FOXGLOVE_LMS)
    Remove-Item Env:FOXGLOVE_LMS
    $bad = Join-Path $tmp 'bad.toml'
    Set-Content -Encoding UTF8 $bad @("lms = 'x", 'address = "http://example.invalid:1234"')
    $r = Get-LmStudioRuntime -TomlPath $bad
    Check 'common: a bad lms line and a non-local address fall back to the defaults' ($r.Address -eq 'http://127.0.0.1:1234' -and $r.Lms -like '*\.lmstudio\bin\lms.exe')
    $r = Get-LmStudioRuntime -TomlPath (Join-Path $tmp 'missing.toml')
    Check 'common: a missing file is the defaults' ($r.Address -eq 'http://127.0.0.1:1234' -and $r.Source -eq 'built-in default')
    $r = Get-LmStudioRuntime
    Check 'common: the checkout''s lm-studio.toml is found and read' ($r.Source -like '*lm-studio.toml' -and $r.Address -eq 'http://127.0.0.1:1234' -and $r.Lms -like '*.lmstudio\bin\lms.exe')

    # --- local-llm -ShowConfig under -File: no hard-coded path, nothing started ---
    $llmText = Get-Content -Raw (Join-Path $tools 'local-llm.ps1')
    Check 'llm: no user path or address hard-coded in the script' ($llmText -notmatch 'C:\\Users\\' -and $llmText -notmatch '127\.0\.0\.1')
    $env:FOXGLOVE_LM_RUNTIME_TOML = $fix
    $o = Invoke-HiddenText $ps @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $tools 'local-llm.ps1'), '-ShowConfig')
    Check 'llm: -ShowConfig prints the file''s lms path and address, exit 0' ($LASTEXITCODE -eq 0 -and $o -match [regex]::Escape('lms=' + (Join-Path $env:LT_FAKE_HOME 'bin\lms.exe')) -and $o -match 'api=http://localhost:4321/v1')
    $o = Invoke-HiddenText $ps @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $tools 'local-llm.ps1'))
    Check 'llm: without files it says so (and starts nothing)' ($LASTEXITCODE -ne 0 -and $o -match 'PromptFile and OutFile are required')
    Remove-Item Env:FOXGLOVE_LM_RUNTIME_TOML

    # --- local-queue under -File: the defaults that need $PSScriptRoot ---
    Set-Content (Join-Path $tmp 'gh.cmd') "@echo off`r`necho []"
    $env:FOXGLOVE_LM_RUNTIME_TOML = $fix
    $o = Invoke-HiddenText $ps @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $tools 'local-queue.ps1'), '-List', '-Gh', (Join-Path $tmp 'gh.cmd'))
    Check 'queue: -File with no -OpsScripts finds scripts\ops (exit 0, no error)' ($LASTEXITCODE -eq 0 -and $o -notmatch 'Cannot|cannot|Exception|is not recognized')
    $o = Invoke-HiddenText $ps @('-NoProfile', '-Command', "`$ErrorActionPreference='Stop'; . '$(Join-Path $tools 'local-queue.ps1')'; Write-Output ('OPS=' + `$OpsScripts); Write-Output ('LMS=' + `$Lms)")
    Check 'queue: OpsScripts defaults to the repo''s scripts\ops' ($o -match [regex]::Escape('OPS=' + (Join-Path $tools '..\scripts\ops')))
    Check 'queue: Lms defaults from the data file' ($o -match [regex]::Escape('LMS=' + (Join-Path $env:LT_FAKE_HOME 'bin\lms.exe')))
    Remove-Item Env:FOXGLOVE_LM_RUNTIME_TOML

    # --- game-check: hideout.exe --gaming first, heuristics when it can't tell ---
    $gc = Join-Path $here 'game-check.ps1'
    $new = Join-Path $tmp 'hideout-new.cmd'
    Set-Content $new @('@echo off', 'echo %* >> "%LQ_DIR%\hub.log"', 'rem --gaming', 'exit /b %LQ_HUB_CODE%')
    $old = Join-Path $tmp 'hideout-old.cmd'
    Set-Content $old @('@echo off', 'echo %* >> "%LQ_DIR%\hub-old.log"', 'exit /b 3')
    $env:LQ_ALLOW_ANY_HIDEOUT_EXE = '1'   # the stubs are .cmd files; the name rule is checked on its own below
    $quiet = 'C:\Program Files\Foo\foo.exe'; $game = 'C:\Program Files (x86)\Steam\steamapps\common\Game\game.exe'
    $env:FOXGLOVE_OPS_GPU_UTIL = '5'
    function Run-Gc([string]$Exe, [string]$Paths, [string]$Code) {
        $env:FOXGLOVE_OPS_GAME_PATHS = $Paths; $env:LQ_HUB_CODE = $Code
        $null = Invoke-HiddenText $ps @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $gc, '-Quiet', '-HideoutExe', $Exe)
        $LASTEXITCODE
    }
    Check 'game-check hub: on (3) is exit 3 with no game process' ((Run-Gc $new $quiet '3') -eq 3 -and (Test-Path (Join-Path $tmp 'hub.log')))
    Check 'game-check hub: off (0) and no game is exit 0' ((Run-Gc $new $quiet '0') -eq 0)
    Check 'game-check hub: off (0) still lets a game process say 3 (never narrower)' ((Run-Gc $new $game '0') -eq 3)
    foreach ($c in '5', '2', '4', '1') {
        Check "game-check hub: can't tell ($c) falls back to the heuristics, no game -> 0" ((Run-Gc $new $quiet $c) -eq 0)
        Check "game-check hub: can't tell ($c) falls back to the heuristics, game -> 3" ((Run-Gc $new $game $c) -eq 3)
    }
    Remove-Item (Join-Path $tmp 'hub-old.log') -ErrorAction SilentlyContinue
    Check 'game-check hub: an exe without --gaming is never run (falls back, exit 0)' ((Run-Gc $old $quiet '0') -eq 0 -and -not (Test-Path (Join-Path $tmp 'hub-old.log')))
    Remove-Item Env:LQ_ALLOW_ANY_HIDEOUT_EXE
    Remove-Item (Join-Path $tmp 'hub.log') -ErrorAction SilentlyContinue
    Check 'game-check hub: a file not named hideout.exe is never run' ((Run-Gc $new $quiet '3') -eq 0 -and -not (Test-Path (Join-Path $tmp 'hub.log')))
    $ghost = Join-Path $tmp 'nothing\hideout.exe'
    Check 'game-check hub: no such exe falls back (exit 0)' ((Run-Gc $ghost $quiet '3') -eq 0)
    # the byte probe itself, on a fixture that is not runnable
    . (Join-Path $here 'hub-gaming.ps1')
    $bin = Join-Path $tmp 'blob.bin'
    $bytes = New-Object byte[] 3000000; [Text.Encoding]::ASCII.GetBytes('--gaming').CopyTo($bytes, 1048572)   # straddles a 1 MiB read
    [IO.File]::WriteAllBytes($bin, $bytes)
    Check 'hub-gaming: the flag is found across a read boundary' (Test-ExeHasGamingFlag $bin)
    [IO.File]::WriteAllBytes($bin, (New-Object byte[] 3000000))
    Check 'hub-gaming: no flag, no match' (-not (Test-ExeHasGamingFlag $bin))
} finally {
    Remove-Item Env:FOXGLOVE_OPS_GAME_PATHS, Env:FOXGLOVE_OPS_GPU_UTIL, Env:FOXGLOVE_OPS_DIR, Env:LQ_DIR, Env:LQ_HUB_CODE, Env:LQ_ALLOW_ANY_HIDEOUT_EXE, Env:LT_FAKE_HOME, Env:FOXGLOVE_LM_RUNTIME_TOML -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($fails) { Write-Host "$fails local-tools test(s) failed"; exit 1 }
Write-Host 'all local-tools tests passed'
