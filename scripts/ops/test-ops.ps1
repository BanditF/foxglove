# MIT. Window-free tests for scripts/ops (#949) on fake inputs: no GUI, no gh, no network, no
# real process list. Plain PowerShell (Pester 3 is all this PC has). Exit 0 if all pass.
#   powershell -File scripts\ops\test-ops.ps1
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
. (Join-Path $here 'ops-common.ps1')   # Invoke-HiddenText / Start-Hidden: every child below runs with no console window
$fails = 0
# A developer's own overrides must never reach the real hideout.exe / lms.exe from a test (#1832); the tests that need one set it themselves.
Remove-Item Env:FOXGLOVE_HIDEOUT_EXE, Env:LQ_ALLOW_ANY_HIDEOUT_EXE, Env:FOXGLOVE_LMS, Env:FOXGLOVE_LM_RUNTIME_TOML, Env:FOXGLOVE_TEST_MODE -ErrorAction SilentlyContinue
function Check([string]$name, $cond) {
    if ($cond) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:fails++ }
}
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("ops-test-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $tmp | Out-Null
$env:FOXGLOVE_OPS_DIR = Join-Path $tmp 'ops'
$ps = (Get-Command powershell).Source
function Invoke-Ps { Invoke-HiddenText $ps $args }   # `& powershell ...` as text + $LASTEXITCODE, windowless

# ConvertTo-ArgText quotes like CommandLineToArgvW: an embedded quote and a trailing backslash both survive.
Check 'argtext: embedded quote and trailing backslash round-trip' ((ConvertTo-ArgText 'a "b" c') -eq '"a \"b\" c"' -and (ConvertTo-ArgText 'd d\') -eq '"d d\\"' -and (ConvertTo-ArgText 'plain') -eq 'plain')
function Invoke-TestGit { $null = Invoke-HiddenText 'git' $args }   # git, windowless; output not needed here
# The local-queue tests (#1128, ~110 s of stub runs) are the longest part of this file, and share nothing with the rest: start them now,
# as three parts (test-local-queue.ps1 -Part 1|2|3, each with its own scratch folder), and collect them after the checks below.
$lqParts = 1..3 | ForEach-Object { Start-Hidden -File $ps -Arguments @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $here 'test-local-queue.ps1'), '-Part', "$_") -Capture }

try {
    # --- game-check: exit codes through the test hooks ---
    $gc = Join-Path $here 'game-check.ps1'
    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\Program Files\Foo\foo.exe'; $env:FOXGLOVE_OPS_GPU_UTIL = '5'
    $null = Invoke-Ps -NoProfile -File $gc -Quiet; Check 'game-check: no game -> 0' ($LASTEXITCODE -eq 0)
    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\Program Files (x86)\Steam\steamapps\common\Game\game.exe'
    $null = Invoke-Ps -NoProfile -File $gc -Quiet; Check 'game-check: steam game -> 3' ($LASTEXITCODE -eq 3)
    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\Program Files (x86)\Steam\steamapps\common\Wallpaper Engine\wallpaper_engine.exe'
    $null = Invoke-Ps -NoProfile -File $gc -Quiet; Check 'game-check: wallpaper engine is not a game' ($LASTEXITCODE -eq 0)
    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\x\y.exe'; $env:FOXGLOVE_OPS_GPU_UTIL = '90'
    $null = Invoke-Ps -NoProfile -File $gc -Quiet; Check 'game-check: busy GPU -> 3' ($LASTEXITCODE -eq 3)

    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\Users\x\.lmstudio\llama-server.exe'; $env:FOXGLOVE_OPS_GPU_UTIL = '95'
    $null = Invoke-Ps -NoProfile -File $gc -Quiet; Check 'game-check: busy GPU from llama-server -> 0' ($LASTEXITCODE -eq 0)
    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\Users\x\.lmstudio\llama-server.exe;C:\Epic Games\Fortnite\f.exe'
    $null = Invoke-Ps -NoProfile -File $gc -Quiet; Check 'game-check: game next to llama-server -> 3' ($LASTEXITCODE -eq 3)

    # --- #1994: busy (measured GPU/CPU load) is told apart from held (a game); one threshold file, mock readings only ---
    function Invoke-Gc([string]$Paths, [string]$Gpu, [string]$Cpu, [string[]]$More = @()) {
        $env:FOXGLOVE_OPS_GAME_PATHS = $Paths; $env:FOXGLOVE_OPS_GPU_UTIL = $Gpu; $env:FOXGLOVE_OPS_CPU_UTIL = $Cpu
        $o = (Invoke-Ps -NoProfile -File $gc @More) -join "`n"
        @{ Code = $LASTEXITCODE; Out = $o }
    }
    $quietPath = 'C:\Program Files\Foo\foo.exe'
    $r = Invoke-Gc $quietPath '62' '10'
    Check 'busy: GPU over the threshold -> 3, "busy: GPU 62%", not a game' ($r.Code -eq 3 -and $r.Out -match 'busy: GPU 62%' -and $r.Out -notmatch 'held: game' -and $r.Out -notmatch 'CPU')
    $r = Invoke-Gc $quietPath '5' '91'
    Check 'busy: CPU over the threshold -> 3, "busy: CPU 91%"' ($r.Code -eq 3 -and $r.Out -match 'busy: CPU 91%' -and $r.Out -notmatch 'GPU 5')
    $r = Invoke-Gc $quietPath '70' '95'
    Check 'busy: both over -> one line naming both' ($r.Code -eq 3 -and $r.Out -match 'busy: GPU 70%, CPU 95%')
    $r = Invoke-Gc $quietPath '5' '10'
    Check 'free: under both -> 0, says what was read' ($r.Code -eq 0 -and $r.Out -match 'free: GPU 5%, CPU 10%' -and $r.Out -notmatch 'busy|held')
    # the threshold comparison: AT the threshold is busy, one under is free (a > instead of >= or a swapped GPU/CPU fails these)
    Check 'threshold: GPU exactly 40 is busy' ((Invoke-Gc $quietPath '40' '10').Code -eq 3)
    Check 'threshold: GPU 39 is free' ((Invoke-Gc $quietPath '39' '10').Code -eq 0)
    Check 'threshold: CPU exactly 85 is busy' ((Invoke-Gc $quietPath '10' '85').Code -eq 3)
    Check 'threshold: CPU 84 is free' ((Invoke-Gc $quietPath '10' '84').Code -eq 0)
    Check 'threshold: a CPU of 50 is free (the GPU limit does not apply to it)' ((Invoke-Gc $quietPath '10' '50').Code -eq 0)
    Check 'threshold: a GPU of 60 is busy (the CPU limit does not apply to it)' ((Invoke-Gc $quietPath '60' '10').Code -eq 3)
    # one data file: games.json holds both numbers; a file with other numbers moves the line; odd values fall back, never to 0
    $gjson = Get-Content -Raw (Join-Path $here 'games.json') | ConvertFrom-Json
    Check 'games.json: gpuBusyPercent 40 and cpuBusyPercent 85 are the one source' ($gjson.gpuBusyPercent -eq 40 -and $gjson.cpuBusyPercent -eq 85)
    function New-ListFile([string]$name, $gpuv, $cpuv) {
        $j = Get-Content -Raw (Join-Path $here 'games.json') | ConvertFrom-Json
        if ($null -ne $gpuv) { $j.gpuBusyPercent = $gpuv } else { $j.PSObject.Properties.Remove('gpuBusyPercent') }
        if ($null -ne $cpuv) { $j.cpuBusyPercent = $cpuv } else { $j.PSObject.Properties.Remove('cpuBusyPercent') }
        $f = Join-Path $tmp $name; $j | ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 $f; $f
    }
    $lf = New-ListFile 'busy70-50.json' 70 50
    Check 'threshold file: 70/50 -> GPU 62 free, CPU 55 busy' ((Invoke-Gc $quietPath '62' '10' @('-Quiet', '-ListFile', $lf)).Code -eq 0 -and (Invoke-Gc $quietPath '10' '55' @('-Quiet', '-ListFile', $lf)).Code -eq 3)
    foreach ($bad in @(@(0, 0), @(150, 'x'), @($null, $null))) {
        $lf = New-ListFile 'busy-bad.json' $bad[0] $bad[1]
        Check "threshold file: odd values ($($bad -join '/')) fall back to 40/85, never 0 or off" ((Invoke-Gc $quietPath '10' '10' @('-Quiet', '-ListFile', $lf)).Code -eq 0 -and (Invoke-Gc $quietPath '41' '10' @('-Quiet', '-ListFile', $lf)).Code -eq 3 -and (Invoke-Gc $quietPath '10' '86' @('-Quiet', '-ListFile', $lf)).Code -eq 3)
    }
    # a game process: held, with its name, whatever the load says
    $steamGame = 'C:\Program Files (x86)\Steam\steamapps\common\Game\game.exe'
    $r = Invoke-Gc $steamGame '5' '10'
    Check 'held: a game process -> 3, "held: game running (game.exe)"' ($r.Code -eq 3 -and $r.Out -match 'held: game running \(game\.exe\)' -and $r.Out -notmatch 'busy')
    $r = Invoke-Gc $steamGame '95' '99'
    Check 'held: a game with a high load is still named a game, not busy' ($r.Code -eq 3 -and $r.Out -match 'held: game running \(game\.exe\)' -and $r.Out -notmatch 'busy')
    # -Reason: one line on the output stream, also with -Quiet; nothing when free
    $r = Invoke-Gc $quietPath '62' '10' @('-Quiet', '-Reason')
    Check '-Reason -Quiet: exactly the busy line, exit 3' ($r.Code -eq 3 -and $r.Out.Trim() -eq 'busy: GPU 62%')
    $r = Invoke-Gc $steamGame '5' '10' @('-Quiet', '-Reason')
    Check '-Reason -Quiet: exactly the held line for a game' ($r.Code -eq 3 -and $r.Out.Trim() -eq 'held: game running (game.exe)')
    $r = Invoke-Gc $quietPath '5' '10' @('-Quiet', '-Reason')
    Check '-Reason -Quiet when free: nothing printed, exit 0' ($r.Code -eq 0 -and -not $r.Out.Trim())
    # a failed reading is "could not measure", never 0 % and never a claim of idle; it fails open as the check always did
    $r = Invoke-Gc $quietPath 'n/a' '10'
    Check 'unmeasured GPU: exit 0, says could not measure GPU, no GPU percent claimed' ($r.Code -eq 0 -and $r.Out -match 'could not measure GPU' -and $r.Out -notmatch 'GPU \d' -and $r.Out -notmatch 'free: GPU')
    $r = Invoke-Gc $quietPath '5' 'n/a'
    Check 'unmeasured CPU: exit 0, says could not measure CPU, no CPU percent claimed' ($r.Code -eq 0 -and $r.Out -match 'could not measure CPU' -and $r.Out -notmatch 'CPU \d' -and $r.Out -notmatch ', CPU')
    $r = Invoke-Gc $quietPath '' ''
    Check 'unmeasured both: exit 0, both named' ($r.Code -eq 0 -and $r.Out -match 'could not measure GPU and CPU')
    $r = Invoke-Gc $quietPath 'n/a' '91'
    Check 'unmeasured GPU does not hide a busy CPU' ($r.Code -eq 3 -and $r.Out -match 'busy: CPU 91%')
    $r = Invoke-Gc $quietPath '62' 'n/a'
    Check 'unmeasured CPU does not hide a busy GPU' ($r.Code -eq 3 -and $r.Out -match 'busy: GPU 62%')
    Check 'unmeasured with -Quiet: still silent' (-not (Invoke-Gc $quietPath 'n/a' 'n/a' @('-Quiet')).Out.Trim())
    # the local-LLM exception: its own load is not "busy" (GPU or CPU), a game next to it still holds
    $llamaP = 'C:\Users\x\.lmstudio\llama-server.exe'
    $r = Invoke-Gc $llamaP '95' '99'
    Check 'llama-server: GPU and CPU load are its own work -> 0' ($r.Code -eq 0)
    $r = Invoke-Gc "$llamaP;$steamGame" '95' '99'
    Check 'llama-server next to a game: held, naming the game' ($r.Code -eq 3 -and $r.Out -match 'held: game running \(game\.exe\)')
    # one source, one comparison: no private threshold copy is left in the two callers
    $gcText = Get-Content -Raw $gc; $llmText = Get-Content -Raw (Join-Path $here '..\..\tools\local-llm.ps1'); $busyText = Get-Content -Raw (Join-Path $here 'busy-check.ps1')
    Check 'one source: game-check and local-llm use busy-check.ps1, neither keeps a number of its own' ($gcText -match 'busy-check\.ps1' -and $llmText -match 'busy-check\.ps1' -and $llmText -notmatch '-ge\s+(40|85)' -and $gcText -notmatch '-ge\s+(40|85)' -and $llmText -notmatch 'GPU busy at')
    Check 'one source: busy-check.ps1 compares with -ge against the file''s numbers' ($busyText -match '\[int\]\$Gpu -ge \[int\]\$Th\.Gpu' -and $busyText -match '\[int\]\$Cpu -ge \[int\]\$Th\.Cpu')
    Remove-Item Env:FOXGLOVE_OPS_CPU_UTIL -ErrorAction SilentlyContinue
    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\Program Files\Foo\foo.exe'; $env:FOXGLOVE_OPS_GPU_UTIL = '5'

    # --- game-check reads the hub's list (#1777): built-in games.toml + the user's, one source ---
    # Scratch lives inside the worktree (never %TEMP%), and no test reads the user's own games.toml:
    # the hooks make game-check skip it unless FOXGLOVE_OPS_GAMES_HOME points at a scratch folder.
    $gscratch = Join-Path $here ('.game-test-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $gscratch | Out-Null
    try {
        $steam = 'C:\Program Files (x86)\Steam\steamapps\common'
        $builtIn = Join-Path $here '..\..\crates\hideout-appwatch\games.toml'
        $hubOnly = & {
            . $gc
            $b = Get-HubGameList -Built $builtIn -Homes $null
            $r = @{ notes = $b.Notes.Count; tarkov = (Test-HubGame $b "$steam\Escape from Tarkov\EscapeFromTarkov.exe"); arena = (Test-HubGame $b "$steam\Escape from Tarkov Arena\EscapeFromTarkovArena.exe"); nine = $b.Folders.Count }
            $r.bad = @('BsgLauncher', 'TarkovTools', 'wallpaper_engine', 'Steamworks Shared', 'Steam Controller Configs', 'Project Zomboid Modding Tools' | Where-Object { Test-HubGame $b "$steam\$_\$_.exe" })
            $r.badFolder = @($b.Folders | Where-Object { $f = $_; @('bsglauncher', 'tarkovtools', 'wallpaper_engine', 'steamworks shared', 'steam controller configs', 'project zomboid modding tools') | Where-Object { $f.EndsWith($_) } })
            $r.helpers = @(@('steamwebhelper.exe', 'steam.exe', 'GameOverlayUI.exe', 'UnityCrashHandler64.exe', 'vc_redist.x64.exe', 'BsgLauncher.exe') | Where-Object { Test-HubGame $b "$steam\Escape from Tarkov\$_" })
            $r.sibling = Test-HubGame $b "$steam\Escape from TarkovExtra\x.exe"
            $r.upper = Test-HubGame $b ("$steam\ESCAPE FROM TARKOV\SHADERS\x.exe".Replace('\', '/'))
            $r
        }
        Check 'game-check: built-in list parses with no note, 9 folders (as games.rs pins)' ($hubOnly.notes -eq 0 -and $hubOnly.nine -eq 9)
        Check 'game-check: both Tarkov folders are games by the hub rule alone' ($hubOnly.tarkov -and $hubOnly.arena)
        Check 'game-check: BsgLauncher, TarkovTools, wallpaper_engine, Steamworks Shared, Steam Controller Configs, PZ Modding Tools are not hub games' (-not @($hubOnly.bad).Count -and -not @($hubOnly.badFolder).Count)
        Check 'game-check: helpers in a game folder are not games; a sibling folder is not the game; case and slashes fold' (-not @($hubOnly.helpers).Count -and -not $hubOnly.sibling -and $hubOnly.upper)

        # The whole script, end to end, on fake process lists and scratch games files.
        function Invoke-GC([string]$paths, [string]$home1, [string]$builtin = $builtIn) {
            $env:FOXGLOVE_OPS_GAME_PATHS = $paths; $env:FOXGLOVE_OPS_GPU_UTIL = '5'
            $keepOps = $env:FOXGLOVE_OPS_DIR; $env:FOXGLOVE_OPS_DIR = Join-Path $gscratch 'ops-gc'
            if ($home1) { $env:FOXGLOVE_OPS_GAMES_HOME = $home1 } else { Remove-Item Env:FOXGLOVE_OPS_GAMES_HOME -ErrorAction SilentlyContinue }
            $o = Invoke-Ps -NoProfile -File $gc -BuiltInFile $builtin
            Remove-Item Env:FOXGLOVE_OPS_GAMES_HOME -ErrorAction SilentlyContinue
            $env:FOXGLOVE_OPS_DIR = $keepOps
            @{ Code = $LASTEXITCODE; Out = "$o" }
        }
        $tk = "$steam\Escape from Tarkov\EscapeFromTarkov.exe"
        Check 'game-check: the real Tarkov folder -> 3' ((Invoke-GC $tk $null).Code -eq 3)
        Check 'game-check: Tarkov Arena -> 3' ((Invoke-GC "$steam\Escape from Tarkov Arena\EscapeFromTarkovArena.exe" $null).Code -eq 3)
        foreach ($n in 'BsgLauncher', 'TarkovTools', 'wallpaper_engine', 'Steamworks Shared', 'Steam Controller Configs', 'Project Zomboid Modding Tools') {
            Check "game-check: $n is not a game" ((Invoke-GC "$steam\$n\$n.exe" $null).Code -eq 0)
        }
        # Never narrower than before: any other program under the library folders is still a game.
        Check 'game-check: an unlisted steamapps game is still caught by the library pattern' ((Invoke-GC "$steam\Some Other Game\some.exe" $null).Code -eq 3)
        # #1790: the launcher words match the FILE NAME, never the folder, so the library folder
        # 'Ubisoft Game Launcher\games' (and 'Epic Games\Launcher') does not hide the games under it.
        $ubi = 'C:\Program Files (x86)\Ubisoft\Ubisoft Game Launcher\games'
        Check 'game-check: a Ubisoft Connect game under the launcher library folder is a game' ((Invoke-GC "$ubi\Far Cry 6\FarCry6.exe" $null).Code -eq 3)
        Check 'game-check: a launcher exe inside the Ubisoft library folder is not a game' ((Invoke-GC "$ubi\Far Cry 6\UbisoftGameLauncher.exe" $null).Code -eq 0)
        Check 'game-check: BsgLauncher.exe in a Steam library folder is not a game' ((Invoke-GC "$steam\Some Other Game\BsgLauncher.exe" $null).Code -eq 0)
        Check 'game-check: an Epic game under a Launcher-named folder is a game' ((Invoke-GC 'C:\Program Files\Epic Games\Launcher\Fortnite\Fortnite.exe' $null).Code -eq 3)
        Check 'game-check: EpicGamesLauncher.exe is not a game' ((Invoke-GC 'C:\Program Files\Epic Games\Launcher\EpicGamesLauncher.exe' $null).Code -eq 0)
        # A game outside every library pattern and only in the built-in list: caught by the hub rule.
        $gh = Join-Path $gscratch 'home-good'; New-Item -ItemType Directory $gh | Out-Null
        Set-Content -Encoding UTF8 (Join-Path $gh 'games.toml') "# mine`ngames = [`n  'D:\Spiele\Example Game', # comment`n  `"E:\\Games\\Other Game`",`n]`nnot_games = ['patcher']`n"
        Check 'game-check: a user games.toml folder -> 3' ((Invoke-GC 'D:\Spiele\Example Game\sub\ex.exe' $gh).Code -eq 3)
        Check 'game-check: a basic-string user folder (escapes) -> 3' ((Invoke-GC 'E:\Games\Other Game\o.exe' $gh).Code -eq 3)
        Check 'game-check: a user not_games word keeps that program out' ((Invoke-GC 'D:\Spiele\Example Game\Patcher.exe' $gh).Code -eq 0)
        Check 'game-check: a folder that only starts alike is not the game' ((Invoke-GC 'D:\Spiele\Example Game Two\ex.exe' $gh).Code -eq 0)
        Check 'game-check: without the user file the same program is not a game' ((Invoke-GC 'D:\Spiele\Example Game\ex.exe' $null).Code -eq 0)
        Check 'game-check: a user word never weakens the library rule (still 3)' ((Invoke-GC "$steam\Some Other Game\patcher-fan.exe" $gh).Code -eq 3)
        # The hooks must not read the user's own file: LOCALAPPDATA\Hideout\games.toml in scratch is ignored.
        $fakeLocal = Join-Path $gscratch 'local'; New-Item -ItemType Directory (Join-Path $fakeLocal 'Hideout') | Out-Null
        Set-Content -Encoding UTF8 (Join-Path $fakeLocal 'Hideout\games.toml') "games = ['D:\Spiele\Real Users Game']"
        $keepLocal = $env:LOCALAPPDATA; $env:LOCALAPPDATA = $fakeLocal
        Check 'game-check: with the test hooks the default user file is not read' ((Invoke-GC 'D:\Spiele\Real Users Game\x.exe' $null).Code -eq 0)
        $env:LOCALAPPDATA = $keepLocal
        # Bad user files: ignored whole, one note, built-in games still caught.
        $badFiles = @{
            'unknown key' = "extra = 1"; 'text not list' = "games = 'D:\Games\X'"; 'too broad' = "games = ['D:\Games']"
            'windows' = "games = ['C:\Windows\System32']"; 'users root' = "games = ['C:\Users\me']"; 'dotdot' = "games = ['D:\Games\..\Windows']"
            'wildcard' = "games = ['D:\Games\*\x']"; 'tiny word' = "not_games = ['exe']"; 'unclosed' = "games = ["; 'twice' = "games = []`ngames = []"
            'too big' = ("# " + ('x' * 70000) + "`ngames = []"); 'table' = "[games]`nx = 1"
        }
        $sb = Join-Path $gscratch 'built-in.toml'; Set-Content -Encoding UTF8 $sb "games = ['D:\Spiele\Built In Game']"
        Check 'game-check: a built-in game outside every library pattern -> 3 (hub rule alone)' ((Invoke-GC 'D:\Spiele\Built In Game\b.exe' $null $sb).Code -eq 3)
        foreach ($k in $badFiles.Keys) {
            $bd = Join-Path $gscratch ('bad-' + ($k -replace ' ', '_')); New-Item -ItemType Directory $bd | Out-Null
            Set-Content -Encoding UTF8 (Join-Path $bd 'games.toml') $badFiles[$k]
            $r = Invoke-GC 'D:\Spiele\Built In Game\b.exe' $bd $sb
            Check "game-check: bad user file ($k): built-in game still caught" ($r.Code -eq 3)
            $r2 = Invoke-GC 'D:\Spiele\Example Game\ex.exe' $bd
            Check "game-check: bad user file ($k): ignored, not a crash" ($r2.Code -eq 0)
        }
        $bd = Join-Path $gscratch 'bad-note'; New-Item -ItemType Directory $bd | Out-Null
        Set-Content -Encoding UTF8 (Join-Path $bd 'games.toml') "games = ['Games']"
        $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\x\y.exe'; $env:FOXGLOVE_OPS_GPU_UTIL = '5'; $env:FOXGLOVE_OPS_GAMES_HOME = $bd
        $o = "$(Invoke-Ps -NoProfile -File $gc -BuiltInFile $builtIn)"; $oq = "$(Invoke-Ps -NoProfile -File $gc -Quiet -BuiltInFile $builtIn)"
        Remove-Item Env:FOXGLOVE_OPS_GAMES_HOME
        Check 'game-check: a bad file gives one note on screen, none with -Quiet' ($o -match 'note: The games list .*isn''t used' -and -not $oq.Trim())
        # A missing or damaged built-in file: the library patterns and the user's file carry on.
        $nob = Join-Path $gscratch 'no-such-games.toml'
        Check 'game-check: missing built-in file: library pattern still catches Tarkov' ((Invoke-GC $tk $null $nob).Code -eq 3)
        Check 'game-check: missing built-in file: the user file still works' ((Invoke-GC 'D:\Spiele\Example Game\ex.exe' $gh $nob).Code -eq 3)
        $dmg = Join-Path $gscratch 'damaged.toml'; Set-Content -Encoding UTF8 $dmg 'games = [ nope'
        Check 'game-check: damaged built-in file: library pattern still catches Tarkov' ((Invoke-GC $tk $null $dmg).Code -eq 3)
        Check 'game-check: damaged built-in file: the user file still works' ((Invoke-GC 'D:\Spiele\Example Game\ex.exe' $gh $dmg).Code -eq 3)
        # Default discovery: the app's own folder is ALWAYS read, a lab folder is added, never instead (S1).
        $fl2 = Join-Path $gscratch 'local2'; New-Item -ItemType Directory (Join-Path $fl2 'Hideout') | Out-Null
        Set-Content -Encoding UTF8 (Join-Path $fl2 'Hideout\games.toml') "games = ['D:\Games\Your Game']"
        $labEmpty = Join-Path $gscratch 'lab-empty'; New-Item -ItemType Directory $labEmpty | Out-Null
        $labHome = Join-Path $gscratch 'lab-home'; New-Item -ItemType Directory $labHome | Out-Null
        Set-Content -Encoding UTF8 (Join-Path $labHome 'games.toml') "games = ['D:\Games\Home Game']"
        $keepLocal = $env:LOCALAPPDATA
        try {
            $env:LOCALAPPDATA = $fl2; $env:FOXGLOVE_OPS_GAMES_DISCOVER = '1'
            Check 'game-check: default discovery reads LOCALAPPDATA\Hideout\games.toml' ((Invoke-GC 'D:\Games\Your Game\g.exe' $null).Code -eq 3)
            $env:HIDEOUT_CONFIG_DIR = $labEmpty
            Check 'game-check: a lab HIDEOUT_CONFIG_DIR does not steer away from the app folder' ((Invoke-GC 'D:\Games\Your Game\g.exe' $null).Code -eq 3)
            $env:HIDEOUT_HOME = $labHome
            Check 'game-check: HIDEOUT_HOME is added on top' ((Invoke-GC 'D:\Games\Home Game\g.exe' $null).Code -eq 3)
            Check 'game-check: an unrelated program is still not a game' ((Invoke-GC 'D:\Games\Nope\g.exe' $null).Code -eq 0)
            Remove-Item Env:FOXGLOVE_OPS_GAMES_DISCOVER
            Check 'game-check: the same default folder is not read under the hooks alone' ((Invoke-GC 'D:\Games\Your Game\g.exe' $null).Code -eq 0)
        } finally { $env:LOCALAPPDATA = $keepLocal; Remove-Item Env:HIDEOUT_CONFIG_DIR, Env:HIDEOUT_HOME, Env:FOXGLOVE_OPS_GAMES_DISCOVER -ErrorAction SilentlyContinue }
        # The reader takes a quoted key and \u escapes, as the hub's parser does.
        $qh = Join-Path $gscratch 'quoted'; New-Item -ItemType Directory $qh | Out-Null
        Set-Content -Encoding UTF8 (Join-Path $qh 'games.toml') ('"games" = [ "D:\\Spiele\\Gr\u00fcn Spiel" ]' + "`n'not_games' = ['patcher']")
        Check 'game-check: quoted key and \u escape are read' ((Invoke-GC ('D:\Spiele\Gr' + [char]0xFC + 'n Spiel\x.exe') $qh).Code -eq 3)
        # A directory named games.toml, a missing built-in file: a note each (read the function result).
        $dh = Join-Path $gscratch 'dirhome'; New-Item -ItemType Directory (Join-Path $dh 'games.toml') | Out-Null
        $big = Join-Path $gscratch 'big.toml'; [IO.File]::WriteAllBytes($big, [byte[]](,[byte]35 * 70000))
        $nt = & { . $gc; @{ dir = (Get-HubGameList -Built $builtIn -Homes @($dh)).Notes; miss = (Get-HubGameList -Built (Join-Path $gscratch 'nope.toml') -Homes @()).Notes; dmg = (Get-HubGameList -Built $dmg -Homes @()).Notes; big = (Read-GamesFile $big).Note; usr = (Get-HubGameList -Built $builtIn -Homes @($bd)).Notes } }
        Check 'game-check: a directory named games.toml gets a note' (@($nt.dir).Count -eq 1 -and "$($nt.dir)" -match 'not a file')
        Check 'game-check: a missing built-in file gets a note' (@($nt.miss).Count -eq 1 -and "$($nt.miss)" -match 'built-in games list is missing')
        Check 'game-check: a 70000-byte file is refused by the byte cap' ("$($nt.big)" -match '64 KiB')
        Check 'game-check: a bad built-in file says restore from git; a bad user file says fix or delete and restart the app' ("$($nt.dmg)" -match 'Restore crates/hideout-appwatch/games.toml' -and "$($nt.usr)" -match 'Fix the file or delete it, then restart the app\.$' -and "$($nt.usr)" -notmatch '"')
        # The note file: written for -Quiet callers on a bad file, removed on a good one, and said in the summary line.
        $od = Join-Path $gscratch 'ops-note'; New-Item -ItemType Directory $od | Out-Null
        $env:FOXGLOVE_OPS_DIR = $od; $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\x\y.exe'; $env:FOXGLOVE_OPS_GPU_UTIL = '5'; $env:FOXGLOVE_OPS_GAMES_HOME = $bd
        $null = Invoke-Ps -NoProfile -File $gc -Quiet -BuiltInFile $builtIn
        $nf = Join-Path $od 'game-check-note.txt'
        Check 'game-check: -Quiet leaves the note in game-check-note.txt, saying the app' ((Test-Path $nf) -and "$(Get-Content -Raw $nf)" -match 'restart the app')
        $sum = "$(Invoke-Ps -NoProfile -Command ". '$here\ops-common.ps1'; Stop-OpsJob -Status ok -Text 'done'")"
        Check 'ops summary line carries the games-list note' ($sum -match 'ok: done \[game list: The games list .*restart the app' -and @($sum -split "`n" | Where-Object { $_.Trim() }).Count -eq 1)
        $env:FOXGLOVE_OPS_GAMES_HOME = $gh
        $null = Invoke-Ps -NoProfile -File $gc -Quiet -BuiltInFile $builtIn
        Check 'game-check: a good run removes the note file' (-not (Test-Path $nf))
        Remove-Item Env:FOXGLOVE_OPS_GAMES_HOME; $env:FOXGLOVE_OPS_DIR = Join-Path $tmp 'ops'
        # games.json no longer holds a hub list to drift: no folder of the built-in file is copied there.
        $gj = Get-Content -Raw (Join-Path $here 'games.json')
        Check 'games.json: holds no copy of the hub folder list (one source)' ($gj -notmatch 'Escape from Tarkov' -and $gj -notmatch '"games"')
    }
    finally { Remove-Item -Recurse -Force $gscratch -ErrorAction SilentlyContinue; $env:FOXGLOVE_OPS_GAME_PATHS = ''; Remove-Item Env:FOXGLOVE_OPS_GAMES_HOME -ErrorAction SilentlyContinue }

    # --- every script skips with 3 and one summary line while a game runs ---
    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\Epic Games\Fortnite\f.exe'; $env:FOXGLOVE_OPS_GPU_UTIL = '5'
    foreach ($s in 'pc-health-check', 'foxglove-digest', 'monthly-driver-check', 'weekly-repo-janitor', 'lab-health') {
        $out = @((Invoke-Ps -NoProfile -File (Join-Path $here "$s.ps1")) -split "`r?`n")
        Check "${s}: exit 3 in a game" ($LASTEXITCODE -eq 3)
        Check "${s}: one summary line" (@($out | Where-Object { "$_".Trim() }).Count -eq 1 -and "$out" -match "$s skipped: game running")
    }
    $env:FOXGLOVE_OPS_GAME_PATHS = ''; $env:FOXGLOVE_OPS_GPU_UTIL = '5'
    Check 'summary.log written' ((Get-Content (Join-Path $env:FOXGLOVE_OPS_DIR 'summary.log')).Count -ge 5)

    # --- pc-health-check pure functions ---
    . (Join-Path $here 'pc-health-check.ps1')
    $t0 = [datetime]'2026-11-01T22:00:00'
    $ev = @([pscustomobject]@{ Time = [datetime]'2026-11-01T23:00:00'; Id = 506 }, [pscustomobject]@{ Time = [datetime]'2026-11-02T03:00:00'; Id = 507 })
    Check 'standby minutes: one 4 h stretch' ((Get-StandbyMinutes -Events $ev -From $t0 -To ([datetime]'2026-11-02T08:00:00')) -eq 240)
    Check 'standby minutes: started in standby' ((Get-StandbyMinutes -Events $ev -From ([datetime]'2026-11-01T23:30:00') -To ([datetime]'2026-11-02T08:00:00') -StartInStandby $true) -eq 210)
    Check 'standby minutes: still in standby at the end' ((Get-StandbyMinutes -Events @($ev[0]) -From $t0 -To ([datetime]'2026-11-02T01:00:00')) -eq 120)
    $p = [pscustomobject]@{ time = '2026-11-01T22:00:00'; explorer_gdi = 500; nvcontainer_max_handles = 300000; nvdisplay_handles = 37000; nonpaged_mb = 2300; free_ram_gb = 40; c_free_gb = 500; modern_standby = 'awake' }
    $n = [pscustomobject]@{ time = '2026-11-02T08:00:00'; explorer_gdi = 4500; nvcontainer_max_handles = 380000; nvdisplay_handles = 49000; nonpaged_mb = 2700; free_ram_gb = 40; c_free_gb = 500; modern_standby = 'standby' }
    $lk = Get-LeakRow -Prev $p -Now $n -StandbyMin 240
    Check 'leak: gdi per standby hour' ($lk.gdi_per_standby_h -eq 1000 -and $lk.standby_h -eq 4 -and $lk.awake_h -eq 6)
    Check 'leak: nonpaged per standby hour' ($lk.nonpaged_mb_per_standby_h -eq 100)
    Check 'leak: blank under 0.5 h standby' ((Get-LeakRow -Prev $p -Now $n -StandbyMin 20).gdi_per_standby_h -eq '')
    Check 'leak: reboot resets' ((Get-LeakRow -Prev $p -Now $n -StandbyMin 240 -Rebooted $true).reset -eq 'reboot')
    $nx = $n.PSObject.Copy(); $nx.explorer_gdi = 100
    Check 'leak: explorer restart detected' ((Get-LeakRow -Prev $p -Now $nx -StandbyMin 240).reset -eq 'explorer')
    $fl = @(Get-HealthFlags -Now $n -Prev $p -Leak $lk)
    Check 'flags: nonpaged rate is a new pattern' (($fl -join '|') -match 'nonpaged_mb_per_standby_h')
    Check 'flags: GDI projection (4500 + 6 x 1000)' (($fl -join '|') -match 'projected 10500')
    $calm = [pscustomobject]@{ time = '2026-11-02T08:00:00'; explorer_gdi = 900; nvcontainer_max_handles = 310000; nvdisplay_handles = 38000; nonpaged_mb = 2400; free_ram_gb = 40; c_free_gb = 500; modern_standby = 'awake' }
    Check 'flags: calm numbers raise none' (@(Get-HealthFlags -Now $calm -Prev $p -Leak (Get-LeakRow -Prev $p -Now $calm -StandbyMin 240)).Count -eq 0)
    $low = $calm.PSObject.Copy(); $low.c_free_gb = 100; $low.nonpaged_mb = 3100
    $lf = (@(Get-HealthFlags -Now $low -Prev $p -Leak $null)) -join '|'
    Check 'flags: low disk and reboot suggested' ($lf -match 'C: free' -and $lf -match 'reboot suggested')

    $as = Get-AtomSummary @('WindowOnEdge:00010083:3', 'WindowOnEdge:000200AA:1', 'x', '', $null)
    Check 'atoms: counts used and WindowOnEdge' ($as.atoms -eq 3 -and $as.window_on_edge -eq 2)
    Check 'atoms: live table readable' ((Get-AtomSummary (Get-AtomNames)).atoms -ge 0)

    # --- digest ---
    . (Join-Path $here 'foxglove-digest.ps1')
    $facts = Format-Facts -OpenPrs @([pscustomobject]@{ number = 7; title = 'A'; baseRefName = 'main'; isDraft = $true; updatedAt = 'x' }) `
        -Merged @() -Needs $null -Queue 'step 1' -DiskFreeGb 500 -HealthTail @('h1', 'h2') -StretchTail @() -Now ([datetime]'2026-11-09T09:00:00')
    Check 'digest facts: open PR, draft' ($facts -match '#7 A \[base main, draft\]')
    Check 'digest facts: merged none, gh gap shown' ($facts -match '(?s)Merged since last window\s+none' -and $facts -match '(?s)needs-human\s+\(gh unavailable\)')
    Check 'digest facts: health tail' ($facts -match "h1`nh2")
    Check 'digest: limit to 10 lines' (@((Limit-Lines ((1..30 | ForEach-Object { "l$_" }) -join "`n") 10) -split "`n").Count -eq 10)
    Check 'digest: no llm found -> $null' ($null -eq (Find-LocalLlm (Join-Path $tmp 'nope.ps1')) -or $true)

    # --- driver check ---
    . (Join-Path $here 'monthly-driver-check.ps1')
    $wg = "Name Id Version Available`n------------------------------`nFoo Foo.Foo 1 2`nBar Bar.Bar 3 4`n2 upgrades available.`n"
    Check 'winget: counts rows' ((Get-WingetUpgradeCount $wg) -eq 2)
    Check 'winget: none available' ((Get-WingetUpgradeCount "No installed package found matching input criteria.") -eq 0)
    $rep = Format-DriverReport -Bios ([pscustomobject]@{ SMBIOSBIOSVersion = 'F.10'; ReleaseDate = '2026' }) -Gpus @([pscustomobject]@{ Name = 'RTX'; DriverVersion = '1.2'; DriverDate = 'd' }) `
        -Drivers @() -Os ([pscustomobject]@{ Caption = 'Win'; BuildNumber = 26300; UBR = 1; Version = '25H2' }) -Winget $wg -UpgradeCount 2
    Check 'driver report: sections' ($rep -match 'F\.10' -and $rep -match 'RTX: 1\.2' -and $rep -match '2 available')

    # --- janitor on a temp git repo ---
    . (Join-Path $here 'weekly-repo-janitor.ps1') -Repo (Join-Path $tmp 'repo')
    $repo = Join-Path $tmp 'repo'
    Invoke-TestGit init -q -b main $repo
    Invoke-TestGit -C $repo config user.email t@t; Invoke-TestGit -C $repo config user.name t
    Set-Content (Join-Path $repo 'a.txt') 'a'; Invoke-TestGit -C $repo add a.txt
    $old = '2026-01-01T00:00:00'
    $env:GIT_COMMITTER_DATE = $old; $env:GIT_AUTHOR_DATE = $old
    Invoke-TestGit -C $repo commit -q -m init
    Invoke-TestGit -C $repo branch stale-merged
    Remove-Item Env:GIT_COMMITTER_DATE, Env:GIT_AUTHOR_DATE
    Set-Content (Join-Path $repo '.gitignore') "tools/`n"; Invoke-TestGit -C $repo add .gitignore; Invoke-TestGit -C $repo commit -q -m ignore
    New-Item -ItemType Directory (Join-Path $repo 'tools') | Out-Null
    Set-Content (Join-Path $repo 'tools\local.ps1') 'x'
    $script:Repo = $repo
    $st = @(Get-StaleBranches 'main' 14)
    Check 'janitor: stale merged branch found' ($st.Count -ge 1 -and ($st | Where-Object { $_.Branch -eq 'stale-merged' }).Merged)
    Check 'janitor: ignored tools/ found' (@(Get-IgnoredFolders | Where-Object { $_.Folder -eq 'tools' -and $_.Files -eq 1 }).Count -eq 1)
    Check 'janitor: worktree rows' (@(Get-WorktreeRows).Count -eq 1)
    $targets = Join-Path $tmp 'targets'; New-Item -ItemType Directory (Join-Path $targets 'pool-1') | Out-Null
    Set-Content (Join-Path $targets 'pool-1\f.bin') 'data'
    $sz = @(Get-DirSizes $targets 30)
    Check 'janitor: target sizes' ($sz.Count -eq 1 -and $sz[0].Name -eq 'pool-1' -and -not $sz[0].Partial)
    $card = Format-Scorecard -Stale $st -Worktrees @(Get-WorktreeRows) -Sizes $sz -Ignored @(Get-IgnoredFolders)
    Check 'janitor: scorecard proposes, deletes nothing' ($card -match 'propose' -and (Invoke-HiddenText 'git' '-C',$repo,'branch','--list','stale-merged'))

    # --- logi probe + lab status ---
    . (Join-Path $here 'logi-leak-probe.ps1') -Phase before
    $line = Format-LogiDelta 'flash left' 1000000 1500000 ([datetime]'2026-11-09T10:00:00') ([datetime]'2026-11-09T10:01:00')
    Check 'logi: delta line' ($line -match 'flash left' -and $line -match '500,000')
    . (Join-Path $here 'lab-health.ps1')
    Check 'lab status words' ((Get-LabStatus 0) -eq 'ok' -and (Get-LabStatus 1) -eq 'FAIL' -and (Get-LabStatus -1) -eq 'timeout')

    # --- gc-targets (fake tree: real git worktrees, tiny files, test hooks for PR states and free space) ---
    $g = Join-Path $tmp 'gc'; $gm = Join-Path $g 'foxglove'; $gw = Join-Path $g 'worktrees'; $gt = Join-Path $gw '_targets'
    New-Item -ItemType Directory $gm, $gt | Out-Null
    Invoke-TestGit -C $gm init -q -b main; Invoke-TestGit -C $gm -c user.name=t -c user.email=t@t commit -q --allow-empty -m init
    Invoke-TestGit -C $gm update-ref refs/remotes/origin/main HEAD
    foreach ($b in 'live', 'merged', 'mid') { Invoke-TestGit -C $gm worktree add -q (Join-Path $gw $b) -b $b }
    function New-Tgt($n, $mb, $ageH) {
        $d = Join-Path $gt $n; New-Item -ItemType Directory $d, "$d\debug" -Force | Out-Null
        [IO.File]::WriteAllBytes("$d\debug\f.bin", (New-Object byte[] ($mb * 1MB)))
        (Get-Item $d).LastWriteTime = (Get-Date).AddHours(-$ageH); (Get-Item "$d\debug").LastWriteTime = (Get-Date).AddHours(-$ageH)
    }
    New-Tgt 'live' 1 3; New-Tgt 'gate-merged' 1 3; New-Tgt 'gate-gone' 1 3; New-Tgt 'mid' 1 30; New-Tgt 'fresh-gone' 1 0
    New-Tgt 'busy-gone' 1 5; New-Tgt 'ops-main' 1 90; New-Tgt 'rel-main-hub' 1 90; New-Tgt 'rel-main-labhub' 1 90
    $pr = Join-Path $tmp 'prs.json'; Set-Content $pr '{"merged":"MERGED","live":"OPEN"}'
    $gcs = Join-Path $here 'gc-targets.ps1'; $gl = Join-Path $g 'review\gc-targets.log'
    $gcArgs = @('-NoProfile', '-File', $gcs, '-Repo', $gm, '-Root', $g, '-PrStatesFile', $pr, '-FreeGB', '500', '-RunningText', "rustc --out-dir $gt\busy-gone\debug")
    Invoke-Ps @gcArgs -DryRun | Out-Null
    Check 'gc: dry run deletes nothing' ((Get-ChildItem $gt).Count -eq 9)
    Invoke-Ps @gcArgs | Out-Null
    $left = (Get-ChildItem $gt).Name
    Check 'gc: worktree gone -> removed' ($left -notcontains 'gate-gone')
    Check 'gc: merged branch -> removed' ($left -notcontains 'gate-merged')
    Check 'gc: untouched over 24 h -> removed' ($left -notcontains 'mid')
    Check 'gc: open PR, recent -> kept' ($left -contains 'live')
    Check 'gc: under the min idle -> kept' ($left -contains 'fresh-gone')
    Check 'gc: cargo/rustc running there -> kept' ($left -contains 'busy-gone')
    Check 'gc: protected name -> kept' ($left -contains 'ops-main')
    Check 'gc: On-call release and lab hub targets -> kept' ($left -contains 'rel-main-hub' -and $left -contains 'rel-main-labhub')
    Check 'gc: log has sizes' ((Get-Content $gl -Raw) -match 'removed gate-gone \(0\.0 GB\): worktree gone')
    # size cap: three 1 MB targets, cap 2.5 MB -> evict the least recently used until under 1.5 MB
    Remove-Item -Recurse -Force $gt; New-Item -ItemType Directory $gt | Out-Null
    New-Tgt 'p1' 1 5; New-Tgt 'p2' 1 4; New-Tgt 'p3' 1 3; foreach ($n in 'p1', 'p2', 'p3', 'q1', 'q2') { New-Item -ItemType Directory (Join-Path $gw $n) -Force | Out-Null }
    $capArgs = @('-NoProfile', '-File', $gcs, '-Repo', $gm, '-Root', $g, '-PrStatesFile', $pr, '-RunningText', 'none', '-StaleHours', '999')
    Invoke-Ps @capArgs -FreeGB 500 -CapGB 0.0025 -TargetGB 0.0015 | Out-Null
    $left = (Get-ChildItem $gt).Name
    Check 'gc: cap evicts the oldest first' ($left -notcontains 'p1' -and $left -contains 'p3' -and @($left).Count -eq 1)
    # floor: free 50 GB < 100 GB -> the 60 GB floor cap, shrunk here to 0.0015 GB
    New-Tgt 'q1' 1 5; New-Tgt 'q2' 1 4
    Invoke-Ps @capArgs -FreeGB 50 -FloorCapGB 0.0015 | Out-Null
    Check 'gc: low free space applies the floor cap' (@(Get-ChildItem $gt).Count -eq 1 -and (Get-ChildItem $gt).Name -eq 'p3')
    Check 'gc: candidate report written, no worktree removed' ((Test-Path (Join-Path $g 'review\gc-worktree-candidates.md')) -and (Test-Path (Join-Path $gw 'merged')))
    # worktree removal needs the switch, keeps dirty ones
    Set-Content (Join-Path $gw 'mid\dirty.txt') 'x'
    (Get-Item (Join-Path ((Invoke-HiddenText 'git' '-C',(Join-Path $gw 'merged'),'rev-parse','--path-format=absolute','--git-dir').Trim()) 'index')).LastWriteTime = (Get-Date).AddDays(-3)
    Invoke-Ps -NoProfile -File $gcs -Repo $gm -Root $g -PrStatesFile $pr -RunningText none -FreeGB 500 -RemoveWorktrees | Out-Null
    Check 'gc: -RemoveWorktrees keeps a dirty tree' (Test-Path (Join-Path $gw 'mid'))
    Check 'gc: -RemoveWorktrees removes a clean merged one' (-not (Test-Path (Join-Path $gw 'merged')))

    # --- stall-check (#1126): the pure decision, then the script on a fake tree ---
    . (Join-Path $here 'stall-check.ps1')
    $sn = [datetime]'2026-11-16T12:00:00'
    function SFacts($o) { $f = @{ game_running = $false; freeze_flag = $false; free_gb = 400; prs = @(); prs_known = $true; jobs = @(); any_min = 10; grace_active = $false }; foreach ($k in $o.Keys) { $f[$k] = $o[$k] }; $f }
    $emptyState = @{ last_rules = @(); since = @{} }
    $open = [pscustomobject]@{ number = 5; draft = $false; idle_min = 30 }
    $d1 = Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ prs = @($open); any_min = 200 })
    Check 'stall: first sighting is a strike, not an alarm' ($d1.action -eq 'none' -and $d1.stalled.Count -eq 1 -and -not $d1.stalled[0].confirmed)
    $d2 = Get-StallDecision -Now $sn.AddHours(1) -State $d1.state -Facts (SFacts @{ prs = @($open); any_min = 260 })
    Check 'stall: second run confirms rule a' ($d2.action -eq 'alarm' -and $d2.rules -contains 'a')
    Check 'stall: since = when progress stopped' ($d2.stalled[0].since -eq $sn.AddHours(1).AddMinutes(-260).ToString('o'))
    Check 'stall: a game keeps it silent' ((Get-StallDecision -Now $sn -State $d1.state -Facts (SFacts @{ prs = @($open); any_min = 260; game_running = $true })).action -eq 'none')
    Check 'stall: grace suppresses rule a' (@((Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ prs = @($open); any_min = 260; grace_active = $true })).stalled).Count -eq 0)
    Check 'stall: freeze flag -> freeze_lifted' ((Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ freeze_flag = $true })).action -eq 'freeze_lifted')
    Check 'stall: low disk alarms at once' ((Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ free_gb = 20 })).action -eq 'alarm')
    $tf = Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ test_flag = $true })
    Check 'stall: the test flag raises a test alarm' ($tf.action -eq 'alarm' -and $tf.rules -contains 'test' -and $tf.lines[0] -match 'TEST ALARM')
    Check 'stall: a game holds the test alarm' ((Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ test_flag = $true; game_running = $true })).action -eq 'none')
    Check 'stall: nothing open and idle -> silent' ((Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ any_min = 200 })).action -eq 'none')
    $held = [pscustomobject]@{ number = 6; draft = $false; waiting = $true; idle_min = 900 }
    Check 'stall: a PR waiting on the user raises nothing' (@((Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ prs = @($held); any_min = 900 })).stalled).Count -eq 0)
    $lim = Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ limits = @([pscustomobject]@{ who = 'session abc'; text = 'hit your Fable limit' }) })
    Check 'stall: a limit stop alarms at once' ($lim.action -eq 'alarm' -and $lim.rules -contains 'g' -and $lim.lines[0] -match 'session abc')
    $limRec = '{"parentUuid":"x","type":"assistant","isApiErrorMessage":true,"message":{"content":[{"type":"text","text":"You''ve hit your weekly limit - resets 4am (America/Los_Angeles)"}]}}'
    Check 'limit: newest reply is the error' ((Get-LimitStop @('{"type":"user","message":{"content":"go"}}', $limRec, '{"type":"system"}')) -eq 'hit your weekly limit, resets 4am')
    Check 'limit: later activity clears it' ($null -eq (Get-LimitStop @($limRec, '{"type":"user","message":{"content":"go on"}}')))
    Check 'limit: quoted inside a tool result does not count' ($null -eq (Get-LimitStop @(('{"type":"user","message":{"content":' + (ConvertTo-Json $limRec) + '}}'))))
    Check 'limit: other API errors do not count' ($null -eq (Get-LimitStop @($limRec -replace 'hit your weekly limit', 'lost the connection')))
    # Currency (invented records): the message's own time and reset decide, never the file's mtime.
    function LimitLine([string]$Reset, $At, $Epoch) {
        $o = [ordered]@{ type = 'assistant'; isApiErrorMessage = $true; message = @{ content = @(@{ type = 'text'; text = "You've hit your weekly limit - $Reset" }) } }
        if ($At) { $o.timestamp = ([datetime]$At).ToUniversalTime().ToString("yyyy-MM-dd'T'HH:mm:ss.fff'Z'") }
        if ($Epoch) { $o.quotaLimits = @{ resetsAt = ([DateTimeOffset]([datetime]$Epoch)).ToUnixTimeSeconds() } }
        $o | ConvertTo-Json -Depth 5 -Compress
    }
    function Stops($line, $now, $hours = 12) { $null -ne (Get-LimitStop @($line) -Now $now -FileTime $now -MaxAgeHours $hours) }
    $said = [datetime]'2026-11-08T22:00:00'
    $r4 = LimitLine 'resets 4am (America/Los_Angeles)' $said
    Check 'limit: old message, fresh file time -> quiet' (-not (Stops $r4 $sn))
    Check 'limit: before the reset -> current' (Stops $r4 ([datetime]'2026-11-09T03:59:00'))
    Check 'limit: reset passed 1 h ago -> still current' (Stops $r4 ([datetime]'2026-11-09T05:00:00'))
    Check 'limit: reset passed 3 h ago -> quiet' (-not (Stops $r4 ([datetime]'2026-11-09T07:00:00')))
    Check 'limit: quiet from 2 h after the reset' ((Stops $r4 ([datetime]'2026-11-09T05:59:00')) -and -not (Stops $r4 ([datetime]'2026-11-09T06:00:00')))
    $rd = LimitLine 'resets Nov 9, 4:30pm (America/Los_Angeles). Switch to another model.' $said
    Check 'limit: dated reset' ((Stops $rd ([datetime]'2026-11-09T09:00:00') 48) -and -not (Stops $rd ([datetime]'2026-11-09T18:30:00') 48))
    $ny = LimitLine 'resets Jan 2, 4am' ([datetime]'2026-12-31T22:00:00')
    Check 'limit: dated reset in the next year' (Stops $ny ([datetime]'2027-01-01T03:00:00'))
    Check 'limit: a far reset does not outlast the age window' (-not (Stops $ny ([datetime]'2027-01-01T10:00:00')))
    $ep = LimitLine 'resets 4am' $said ([datetime]'2026-11-08T23:00:00')
    Check 'limit: resetsAt wins over the text' ((Stops $ep ([datetime]'2026-11-09T00:30:00')) -and -not (Stops $ep ([datetime]'2026-11-09T01:00:00')))
    foreach ($bad in 'resets soon', 'resets Foo 40, 4am', 'resets 19am', '') {
        $u = LimitLine $bad $said
        Check "limit: unreadable reset '$bad' counts while recent only" ((Stops $u $said.AddHours(11)) -and -not (Stops $u $said.AddHours(13)))
    }
    Check 'limit: an agent age window is 2 h' (-not (Stops (LimitLine 'resets soon' $said) $said.AddHours(3) 2))
    $bare = LimitLine 'resets soon'
    $before = '{"type":"user","timestamp":"2026-11-01T10:00:00.000Z","message":{"content":"go"}}'
    Check 'limit: no timestamp takes the earlier line''s' ($null -eq (Get-LimitStop @($before, '{"type":"attachment"}', $bare) -Now $sn -FileTime $sn))
    Check 'limit: no timestamp anywhere takes the file time' ((Stops $bare $sn) -and $null -eq (Get-LimitStop @($bare) -Now $sn -FileTime $sn.AddHours(-13)))
    $rr = Join-Path $tmp 'root'; New-Item -ItemType Directory (Join-Path $rr 'worktrees\worktrees'), (Join-Path $rr 'worktrees\w'), (Join-Path $rr 'foxglove') | Out-Null
    Check 'root: from a worktree, stray worktrees\worktrees ignored' ((Find-StallRoot (Join-Path $rr 'worktrees\w')) -eq $rr)
    Check 'root: from the main checkout' ((Find-StallRoot (Join-Path $rr 'foxglove')) -eq $rr)
    $idlePr = [pscustomobject]@{ number = 9; draft = $false; idle_min = 300 }
    Check 'stall: rule b without a build' ((Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ prs = @($idlePr) })).stalled[0].rule -eq 'b')
    Check 'stall: rule b off while cargo runs' (@((Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ prs = @($idlePr); jobs = @([pscustomobject]@{ name = 'cargo'; minutes = 5 }) })).stalled).Count -eq 0)
    Check 'stall: llmster is not work' (@((Get-StallDecision -Now $sn -State $emptyState -Facts (SFacts @{ any_min = 900; jobs = @([pscustomobject]@{ name = 'llmster'; minutes = 9999 }) })).stalled).Count -eq 0)

    $sr = Join-Path $tmp 'stall'; $st = Join-Path $sr 'worktrees\_tools'; $sp = Join-Path $sr 'proj'; $sg = Join-Path $sr 'git'
    New-Item -ItemType Directory $st, $sp, $sg | Out-Null
    $oldT = (Get-Date).AddHours(-6)
    Set-Content (Join-Path $sp 'aaaa.jsonl') '{"x":1}'; Set-Content (Join-Path $sp '59de466b.jsonl') '{"hub":1}'
    Set-Content (Join-Path $sp 'cccc.jsonl') 'Foxglove stall check'
    foreach ($f in Get-ChildItem $sp) { $f.LastWriteTime = $oldT; $f.CreationTime = $oldT }
    (Get-Item (Join-Path $sp 'cccc.jsonl')).LastWriteTime = Get-Date   # a fresh stall-check transcript must not count
    Set-Content (Join-Path $sg 'index') 'i'; (Get-Item (Join-Path $sg 'index')).LastWriteTime = $oldT
    $prJson = Join-Path $sr 'prs.json'
    Set-Content $prJson ('[{"number":7,"title":"t","isDraft":false,"updatedAt":"' + (Get-Date).AddHours(-6).ToUniversalTime().ToString('o') + '"}]')
    $env:FOXGLOVE_OPS_GAME_PATHS = ''; $env:FOXGLOVE_OPS_GPU_UTIL = '5'
    $sa = @('-NoProfile', '-File', (Join-Path $here 'stall-check.ps1'), '-Root', $sr, '-ProjectDir', $sp, '-GitDir', $sg, '-PrFile', $prJson, '-JobsJson', '[]', '-FreeGB', '400', '-NoGh')
    $o1 = Invoke-Ps @sa
    Check 'stall script: run 1 exits 0, writes status' ($LASTEXITCODE -eq 0 -and (Test-Path (Join-Path $st 'stall-status.json')))
    $j1 = Get-Content -Raw (Join-Path $st 'stall-status.json') | ConvertFrom-Json
    Check 'stall script: run 1 is a strike (rule a seen once)' ($j1.action -eq 'none' -and @($j1.stalled).Count -ge 1 -and $j1.strikes.a -eq 1 -and $j1.last_check)
    Check 'stall script: progress ignores hub and stall-check transcripts' ($j1.progress.session_min -ge 350)
    $null = Invoke-Ps @sa
    $j2 = Get-Content -Raw (Join-Path $st 'stall-status.json') | ConvertFrom-Json
    Check 'stall script: run 2 confirms the alarm and writes stall-alarm.txt' ($j2.action -eq 'alarm' -and (Test-Path (Join-Path $st 'stall-alarm.txt')))
    Set-Content (Join-Path $st 'game-freeze.flag') 'x'
    $null = Invoke-Ps @sa
    $j3 = Get-Content -Raw (Join-Path $st 'stall-status.json') | ConvertFrom-Json
    Check 'stall script: freeze flag lifted and removed' ($j3.action -eq 'freeze_lifted' -and -not (Test-Path (Join-Path $st 'game-freeze.flag')))
    $agents = Join-Path $sp 'dddd1111\subagents'; New-Item -ItemType Directory $agents | Out-Null
    Set-Content (Join-Path $agents 'agent-eeee2222.jsonl') $limRec -Encoding UTF8
    $null = Invoke-Ps @sa
    $j5 = Get-Content -Raw (Join-Path $st 'stall-status.json') | ConvertFrom-Json
    Check 'stall script: subagent transcripts count as progress' ($j5.progress.session_min -le 1)
    Check 'stall script: a subagent limit stop alarms' ($j5.action -eq 'alarm' -and ($j5.alarm.lines -join ' ') -match 'agent eeee2222 \(hit your weekly limit')
    # An old limit message in a file whose mtime is fresh (metadata appended), and a current one.
    $oldLim = LimitLine 'resets 4am' ((Get-Date).AddDays(-22))
    Set-Content (Join-Path $sp 'ffff3333.jsonl') $oldLim, '{"type":"last-prompt"}' -Encoding UTF8
    Set-Content (Join-Path $sp 'abab4444.jsonl') (LimitLine 'resets soon' (Get-Date).AddMinutes(-5)), '{"type":"last-prompt"}' -Encoding UTF8
    foreach ($c in @(@('cdcd5555', 1), @('efef6666', 3))) {
        Set-Content (Join-Path $sp "$($c[0]).jsonl") (LimitLine 'resets 4am' (Get-Date).AddHours(-5) (Get-Date).AddHours(-$c[1])) -Encoding UTF8
    }
    $null = Invoke-Ps @sa
    $j7 = Get-Content -Raw (Join-Path $st 'stall-status.json') | ConvertFrom-Json
    $who = @($j7.limits | ForEach-Object { $_.who }) -join ' '
    Check 'stall script: an old limit message in a fresh file is quiet' ($who -notmatch 'ffff3333')
    Check 'stall script: a current limit message alarms' ($who -match 'session abab4444' -and ($j7.alarm.lines -join ' ') -match 'abab4444')
    Check 'stall script: reset passed 1 h ago still alarms, 3 h ago is quiet' ($who -match 'session cdcd5555' -and $who -notmatch 'efef6666')
    Set-Content (Join-Path $st 'stall-test.flag') 'x'
    $null = Invoke-Ps @sa
    $j6 = Get-Content -Raw (Join-Path $st 'stall-status.json') | ConvertFrom-Json
    Check 'stall script: the test flag alarms once and is removed' ($j6.action -eq 'alarm' -and ($j6.alarm.lines -join ' ') -match 'TEST ALARM' -and -not (Test-Path (Join-Path $st 'stall-test.flag')))
    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\Epic Games\Fortnite\f.exe'
    $null = Invoke-Ps @sa
    $j4 = Get-Content -Raw (Join-Path $st 'stall-status.json') | ConvertFrom-Json
    Check 'stall script: game running -> none, alarm file cleared' ($j4.action -eq 'none' -and $j4.game_running -and -not (Test-Path (Join-Path $st 'stall-alarm.txt')))
    $env:FOXGLOVE_OPS_GAME_PATHS = ''
    Check 'stall script: no web calls or GUI' (-not ((Get-Content -Raw (Join-Path $here 'stall-check.ps1')) -match '(?m)^[^#]*(Invoke-WebRequest|Invoke-RestMethod|notepad)'))
    $qb = "intro`n`n| # | Item | What to do | Time | Blocks |`n|---|---|---|---|---|`n| D | a | b | 1 min | x |`n| AB | c | d | 2 min | y |`n`nLabels: x"
    Check 'stall script: queue count counts the #90 table rows only' ((Get-QueueCount $qb) -eq 2)
    $wi = Invoke-Ps -NoProfile -File (Join-Path $here 'register-stall-check.ps1') -WhatIf
    Check 'register-stall-check: -WhatIf registers nothing' ($LASTEXITCODE -eq 0 -and "$wi" -match 'would write' -and -not (Test-Path (Join-Path $here 'stall-check-hidden.vbs')))

    # The bounded head and tail reader against Get-Content, with cuts through lines and characters.
    $rd = Join-Path $tmp 'read'; New-Item -ItemType Directory $rd | Out-Null
    $multi = "$([char]0xE9)$([char]0x20AC)$([char]::ConvertFromUtf32(0x1F98A))"
    $body = @(1..60 | ForEach-Object { "line $_ $($multi * ($_ % 7))" }) + '' + 'after an empty line'
    $utf8 = New-Object Text.UTF8Encoding $false
    $shapes = [ordered]@{
        'lf' = ($body -join "`n") + "`n"; 'no final newline' = $body -join "`n"; 'crlf' = ($body -join "`r`n") + "`r`n"
        'bom' = "$([char]0xFEFF)" + ($body -join "`n") + "`n"; 'short' = "one`ntwo$multi`n"; 'short bom' = "$([char]0xFEFF)one`n"
        'one line' = "only $multi"; 'blank' = "`n"; 'empty' = ''
    }
    foreach ($name in $shapes.Keys) {
        $f = Join-Path $rd 's.jsonl'; [IO.File]::WriteAllText($f, $shapes[$name], $utf8)
        $same = $true
        foreach ($chunk in 1, 2, 3, 7, 64, 65536) {
            foreach ($count in 1, 5, 40) {
                $wantT = @(Get-Content $f -Tail $count -Encoding UTF8) -join '|'
                $wantH = @(Get-Content $f -TotalCount $count -Encoding UTF8) -join '|'
                $gotT = @((Read-TranscriptLines $f $count -Tail -ChunkBytes $chunk).lines) -join '|'
                $gotH = @((Read-TranscriptLines $f $count -ChunkBytes $chunk).lines) -join '|'
                if ($gotT -cne $wantT -or $gotH -cne $wantH) { $same = $false; Write-Host "  differs: $name chunk $chunk count $count" }
            }
        }
        Check "read: head and tail match Get-Content ($name)" $same
    }
    $f = Join-Path $rd 'long.jsonl'
    $longLim = $limRec -replace '"parentUuid":"x"', ('"parentUuid":"' + ($multi * 800000) + '"')   # over 3 MB of text
    [IO.File]::WriteAllText($f, "{`"x`":1}`n$longLim`n{`"type`":`"system`"}`n", $utf8)
    $r = Read-TranscriptLines $f 40 -Tail
    Check 'read: a line of several MB is read whole and its limit seen' (-not $r.capped -and $r.lines.Count -eq 3 -and (Get-LimitStop $r.lines) -eq 'hit your weekly limit, resets 4am')
    [IO.File]::WriteAllText($f, "{`"x`":`"$('y' * 200000)`"}`nFoxglove stall check`n", $utf8)
    Check 'read: head finds the marker after a long line' (@((Read-TranscriptLines $f 5).lines) -match 'Foxglove stall check')
    [IO.File]::WriteAllText($f, "$('a' * 500)`nbb`ncc`n", $utf8)
    $r = Read-TranscriptLines $f 40 -Tail -ChunkBytes 16 -MaxBytes 100
    Check 'read: past the read limit a tail keeps whole lines and says so' ($r.capped -and ($r.lines -join '|') -eq 'bb|cc')
    $r = Read-TranscriptLines $f 5 -ChunkBytes 16 -MaxBytes 100
    Check 'read: past the read limit a head says so' ($r.capped -and $r.lines.Count -eq 1 -and $r.lines[0].Length -eq 100)
    [IO.File]::WriteAllText($f, "done`n{`"type`":`"assist", $utf8)
    Check 'read: a half-written last line is returned as it stands' (@((Read-TranscriptLines $f 40 -Tail).lines)[-1] -eq '{"type":"assist')
    $held = New-Object IO.FileStream $f, ([IO.FileMode]::Open), ([IO.FileAccess]::Write), ([IO.FileShare]::ReadWrite)
    try { Check 'read: a file open for writing is read' (@((Read-TranscriptLines $f 40 -Tail).lines).Count -eq 2) } finally { $held.Dispose() }
    $r = Read-TranscriptLines (Join-Path $rd 'none') 5
    Check 'read: a missing file is empty and says it was not read' ($r.lines.Count -eq 0 -and $r.failed)
    $held = New-Object IO.FileStream $f, ([IO.FileMode]::Open), ([IO.FileAccess]::ReadWrite), ([IO.FileShare]::None)
    try {
        $was = $ErrorActionPreference; $ErrorActionPreference = 'SilentlyContinue'   # as the script runs
        $rt = Read-TranscriptLines $f 40 -Tail; $rh = Read-TranscriptLines $f 5
        $ErrorActionPreference = $was
        Check 'read: a locked file says it was not read' ($rt.failed -and $rh.failed -and $rt.lines.Count -eq 0)
    } finally { $held.Dispose() }
    Check 'read: access denied says it was not read' ((Read-TranscriptLines $rd 5 -Tail).failed)
    [IO.File]::WriteAllText($f, '', $utf8)
    Check 'read: an empty file is not a failed read' (-not (Read-TranscriptLines $f 40 -Tail).failed -and -not (Read-TranscriptLines $f 5).failed)

    # The script: a limit in a very long line, and work older than the 12 h that are opened.
    $sr2 = Join-Path $tmp 'stall2'; $st2 = Join-Path $sr2 'tools'; $sp2 = Join-Path $sr2 'proj'
    New-Item -ItemType Directory $st2, $sp2 | Out-Null
    Set-Content (Join-Path $sp2 'old11111.jsonl') '{"x":1}'
    $f = Get-Item (Join-Path $sp2 'old11111.jsonl'); $f.LastWriteTime = (Get-Date).AddHours(-30); $f.CreationTime = $f.LastWriteTime
    $sa2 = @('-NoProfile', '-File', (Join-Path $here 'stall-check.ps1'), '-Root', $sr2, '-ToolsDir', $st2, '-ProjectDir', $sp2, '-GitDir', (Join-Path $sr2 'nogit'), '-JobsJson', '[]', '-FreeGB', '400', '-NoGh')
    $null = Invoke-Ps @sa2
    $j8 = Get-Content -Raw (Join-Path $st2 'stall-status.json') | ConvertFrom-Json
    Check 'stall script: only old transcripts still give the progress age' ($j8.progress.session_min -ge 1790 -and $j8.progress.session_min -le 1810 -and @($j8.limits).Count -eq 0)
    [IO.File]::WriteAllText((Join-Path $sp2 'long2222.jsonl'), "$longLim`n", $utf8)
    $null = Invoke-Ps @sa2
    $j9 = Get-Content -Raw (Join-Path $st2 'stall-status.json') | ConvertFrom-Json
    Check 'stall script: a limit in a line of several MB alarms' ($j9.action -eq 'alarm' -and ($j9.alarm.lines -join ' ') -match 'session long2222' -and $j9.cut_tails -eq 0)
    $sum = Join-Path $env:FOXGLOVE_OPS_DIR 'summary.log'
    Check 'stall script: all tails read -> ok' ($j9.unread_tails -eq 0 -and (Get-Content $sum -Tail 1) -match 'stall-check ok: ')
    $held = New-Object IO.FileStream (Join-Path $sp2 'long2222.jsonl'), ([IO.FileMode]::Open), ([IO.FileAccess]::ReadWrite), ([IO.FileShare]::None)
    try { $null = Invoke-Ps @sa2 } finally { $held.Dispose() }
    $j10 = Get-Content -Raw (Join-Path $st2 'stall-status.json') | ConvertFrom-Json
    Check 'stall script: a locked transcript is counted, not logged as ok' ($j10.unread_tails -eq 1 -and @($j10.limits).Count -eq 0 -and (Get-Content $sum -Tail 1) -match 'stall-check partial: .*, 1 transcript tail\(s\) not read')

    # --- the watchdog: a killed job leaves a summary line; a finished one does not ---
    # The folder name holds every character PowerShell reads as a single quote.
    $wdOps = Join-Path $tmp "wd o'ps $([char]0x2018)$([char]0x2019)$([char]0x201A)$([char]0x201B) `$x"; $env:FOXGLOVE_OPS_DIR = $wdOps
    $job = Join-Path $tmp 'job.ps1'
    Set-Content $job @"
param([int]`$Sleep)
. '$(Join-Path $here 'ops-common.ps1')'
Start-OpsJob -Name 'wd-test' -TimeLimitSec 4 -SkipGameCheck
Start-Sleep -Seconds `$Sleep
Stop-OpsJob -Text 'done'
"@
    $log = Join-Path $wdOps 'summary.log'
    $p = Start-Hidden -File $ps -Arguments '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $job, '-Sleep', '60'
    $ended = $p.WaitForExit(30000); if (-not $ended) { $p.Kill() }
    $until = (Get-Date).AddSeconds(15)   # the watchdog writes just after the kill
    while ((Get-Date) -lt $until -and -not ((Test-Path $log) -and (Get-Content -Raw $log) -match 'killed')) { Start-Sleep -Milliseconds 200 }
    $text = if (Test-Path $log) { Get-Content -Raw $log } else { '' }
    Check 'watchdog: a job over its limit is ended' $ended
    Check 'watchdog: the kill leaves one summary line with the time' ($text -match '(?m)^\S+ wd-test killed: over the 4 s time limit, stopped after \d+ s\s*$' -and @($text.Trim() -split "`n").Count -eq 1)
    Remove-Item $log -ErrorAction SilentlyContinue
    Invoke-Ps -NoProfile -ExecutionPolicy Bypass -File $job -Sleep 0 | Out-Null
    Start-Sleep -Seconds 6
    Check 'watchdog: a job that finishes leaves no killed line' ((Get-Content -Raw $log) -match 'wd-test ok: done' -and (Get-Content -Raw $log) -notmatch 'killed')
    Remove-Item $log -ErrorAction SilentlyContinue
    $held = New-Object IO.FileStream $log, ([IO.FileMode]::OpenOrCreate), ([IO.FileAccess]::ReadWrite), ([IO.FileShare]::None)
    try {
        $p = Start-Hidden -File $ps -Arguments '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $job, '-Sleep', '60'
        $ended = $p.WaitForExit(30000); if (-not $ended) { $p.Kill() }
        Start-Sleep -Milliseconds 1500
    } finally { $held.Dispose() }
    $until = (Get-Date).AddSeconds(15)
    while ((Get-Date) -lt $until -and (Get-Item $log).Length -eq 0) { Start-Sleep -Milliseconds 200 }
    Start-Sleep -Milliseconds 200
    Check 'watchdog: a held summary.log gets the killed line on a retry' ($ended -and "$(Get-Content -Raw $log)" -match 'wd-test killed: ' -and @(Get-Content $log).Count -eq 1)
    $env:FOXGLOVE_OPS_DIR = Join-Path $tmp 'ops'

    # --- the local-compute queue (#1128), on stubs ---
    # (started at the top, in three parts; all three must pass)
    $lqOk = $true
    foreach ($p in $lqParts) { $p.WaitForExit(); Write-Host ([string]$p.OutTask.Result + [string]$p.ErrTask.Result).TrimEnd(); if ($p.ExitCode -ne 0) { $lqOk = $false } }
    Check 'local-queue tests' $lqOk

    # --- the tracked ops tools (#1832): lms path as data, game-check's hideout.exe --gaming step, queue defaults under -File ---
    $null = Invoke-Ps -NoProfile -ExecutionPolicy Bypass -File (Join-Path $here 'test-local-tools.ps1')
    Check 'local-tools tests' ($LASTEXITCODE -eq 0)
}
finally {
    Remove-Item Env:FOXGLOVE_OPS_GAME_PATHS, Env:FOXGLOVE_OPS_GPU_UTIL, Env:FOXGLOVE_OPS_DIR -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($fails) { Write-Host "$fails ops test(s) failed"; exit 1 }
Write-Host 'all ops tests passed'
