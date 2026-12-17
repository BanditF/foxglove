# MIT. The one shared game check for the ops scripts (#949), moved out of the git-ignored
# tools/local-llm.ps1. Exit 0: free. Exit 3: compute is held (the reason is printed unless -Quiet). Two kinds of hold,
# told apart in the printed words only (#1994; the exit code is the same 3 every caller already reads):
#   held: game running (foo.exe)   Gaming mode is on, or a game process runs
#   busy: GPU 62% / busy: CPU 91%  no game, but the measured load is at or over the threshold in games.json
#                                  (gpuBusyPercent, cpuBusyPercent; busy-check.ps1 is the one place that compares)
# A load that cannot be read (no nvidia-smi, a failed CIM read) is said, "could not measure GPU", and is never
# counted as 0 % or as busy: it does not hold work by itself (the check has always failed open on it).
# The keyboard game layer holds nothing (hideout --gaming exits 0 for it): it pauses nothing, and the free line says so.
# -Reason prints just the reason line on the output stream (also with -Quiet) so a caller can word its own summary.
# One list of games (#1777): the hub's. The built-in crates/hideout-appwatch/games.toml in this
# checkout plus the user's own games.toml next to hideout.toml, with the same rules as the hub
# (games.rs): a program is a game when its file lies in a listed folder (whole path parts) and its
# file name has none of the not_games words; a bad user file is ignored whole, with one note.
# On top of that, ops-only (scripts/ops/games.json): the wide library patterns, the busy thresholds
# and the local-LLM exception. A program is a game when EITHER rule says so, so this check is never
# narrower than before or than the hub; a missing or bad games.toml falls back to the patterns.
# Read-only, no launches.
# Hub first (#1832): before any of that, `hideout.exe --gaming` (contract 1.41: exit 3 = Gaming mode on, 0 = off,
# anything else = can't tell, exit 6 (1.50) = Hideout is still checking for games or can't: unknown, never a hold and never read as off) is asked, through hub-gaming.ps1: only a file named hideout.exe whose bytes carry
# "--gaming" is ever run, windowless, with a 3 s limit. On is exit 3. Off and can't-tell (no app, an older app, a
# timeout, any error) fall back to the rules above, so the check is never narrower than it was. The exe's own line
# (`on (Escape from Tarkov is running)`, `off (keyboard game layer is on; it pauses nothing)`) is only worded, never decides. Under the test hooks
# the installed exe is NOT asked, only one named by -HideoutExe / FOXGLOVE_HIDEOUT_EXE (an override is ignored with one line outside test mode and the hooks, and must be a full path).
#   powershell -File scripts\ops\game-check.ps1 [-Quiet] [-ListFile games.json] [-BuiltInFile games.toml] [-HomeDir extra-dir]
# Test hooks (window-free tests): FOXGLOVE_OPS_GAME_PATHS = semicolon-separated fake process
# paths, FOXGLOVE_OPS_GPU_UTIL / FOXGLOVE_OPS_CPU_UTIL = fake GPU / CPU utilisation percent (a non-number = the
# read failed). When any is set the real process list, nvidia-smi and CPU read are not consulted, and the user's own games.toml is NOT read unless
# FOXGLOVE_OPS_GAMES_HOME names a folder to read it from, or FOXGLOVE_OPS_GAMES_DISCOVER is set (a
# test of the default discovery, with LOCALAPPDATA pointed at scratch). The reader is a little looser
# than the hub in places (one-line lists); that only adds games, do not tighten it.
param(
    [switch]$Quiet,
    [switch]$Reason,      # print only the reason line (held: / busy:) on the output stream, also with -Quiet
    [string]$ListFile = (Join-Path $PSScriptRoot 'games.json'),
    [string]$BuiltInFile = (Join-Path $PSScriptRoot '..\..\crates\hideout-appwatch\games.toml'),
    [string]$HomeDir,
    [string]$HideoutExe   # test override (see hub-gaming.ps1: honoured only under test mode or the test hooks); default: the installed app, unless the test hooks are set
)
. (Join-Path $PSScriptRoot 'ops-common.ps1')
. (Join-Path $PSScriptRoot 'hub-gaming.ps1')
. (Join-Path $PSScriptRoot 'busy-check.ps1')

# --- games.toml: the same file rules as crates/hideout-appwatch/src/games.rs ---
$script:MaxBytes = 64KB; $script:MaxGames = 256; $script:MaxWords = 64

function Get-TomlTokens([string]$t) {
    # Tokens: key words, '=', '[', ']', ',', and strings. Comments and blanks are skipped. Anything
    # else (tables, numbers, multi-line strings) is refused, as the hub refuses what it can't use.
    $tok = New-Object System.Collections.Generic.List[object]
    $i = 0; $n = $t.Length
    while ($i -lt $n) {
        $c = $t[$i]
        if ($c -eq '#') { while ($i -lt $n -and $t[$i] -ne "`n") { $i++ }; continue }
        if ([char]::IsWhiteSpace($c)) { $i++; continue }
        if ('=[],'.Contains([string]$c)) { $tok.Add(@{ k = [string]$c }); $i++; continue }
        if ($c -eq "'") {
            $j = $t.IndexOf("'", $i + 1)
            if ($j -lt 0) { throw 'a quote is not closed' }
            $v = $t.Substring($i + 1, $j - $i - 1)
            if ($v.Contains("`n")) { throw 'a text spans lines' }
            $tok.Add(@{ k = 's'; v = $v }); $i = $j + 1; continue
        }
        if ($c -eq '"') {
            $sb = New-Object System.Text.StringBuilder; $i++; $closed = $false
            while ($i -lt $n) {
                $d = $t[$i]
                if ($d -eq '"') { $closed = $true; $i++; break }
                if ($d -eq "`n") { throw 'a text spans lines' }
                if ($d -eq '\') {
                    if ($i + 1 -ge $n) { throw 'a quote is not closed' }
                    $e = $t[$i + 1]; $i += 2
                    switch ($e) {
                        'n' { [void]$sb.Append("`n") } 't' { [void]$sb.Append("`t") } 'r' { [void]$sb.Append("`r") }
                        'b' { [void]$sb.Append("`b") } 'f' { [void]$sb.Append("`f") }
                        '\' { [void]$sb.Append('\') } '"' { [void]$sb.Append('"') }
                        'u' {
                            if ($i + 4 -gt $n -or $t.Substring($i, 4) -notmatch '^[0-9A-Fa-f]{4}$') { throw 'a text has an escape that is not allowed' }
                            [void]$sb.Append([char][Convert]::ToInt32($t.Substring($i, 4), 16)); $i += 4
                        }
                        default { throw 'a text has an escape that is not allowed' }
                    }
                    continue
                }
                [void]$sb.Append($d); $i++
            }
            if (-not $closed) { throw 'a quote is not closed' }
            $tok.Add(@{ k = 's'; v = $sb.ToString() }); continue
        }
        if ($c -match '[A-Za-z_]') {
            $j = $i; while ($j -lt $n -and $t[$j] -match '[A-Za-z0-9_-]') { $j++ }
            $tok.Add(@{ k = 'w'; v = $t.Substring($i, $j - $i) }); $i = $j; continue
        }
        throw 'it has something that is not a games list line'
    }
    return , $tok
}

function ConvertTo-GameFolder([string]$p) {
    $x = $p.Trim().Replace('/', '\').ToLowerInvariant()
    while ($x.EndsWith('\')) { $x = $x.Substring(0, $x.Length - 1) }
    return $x
}

# Parses games.toml text. Returns @{ Folders; Words } or throws a plain reason for the whole file.
function ConvertFrom-GamesToml([string]$Text) {
    if ([Text.Encoding]::UTF8.GetByteCount($Text) -gt $script:MaxBytes) { throw 'it is longer than 64 KiB' }
    $tok = Get-TomlTokens $Text
    $vals = @{}; $i = 0
    while ($i -lt $tok.Count) {
        if ($tok[$i].k -ne 'w' -and $tok[$i].k -ne 's') { throw 'a line does not start with games or not_games' }
        $key = $tok[$i].v
        if ($key -ne 'games' -and $key -ne 'not_games') { throw "it has a line '$key' that is not allowed; only games and not_games are" }
        if ($vals.ContainsKey($key)) { throw "$key is there twice" }
        $i++
        if ($i -ge $tok.Count -or $tok[$i].k -ne '=') { throw "$key needs an = and a list" }
        $i++
        if ($i -ge $tok.Count -or $tok[$i].k -ne '[') { throw "$key must be a list of text in quotes" }
        $i++; $items = New-Object System.Collections.Generic.List[string]
        while ($true) {
            if ($i -ge $tok.Count) { throw "$key list is not closed" }
            if ($tok[$i].k -eq ']') { $i++; break }
            if ($tok[$i].k -ne 's') { throw "$key must be a list of text in quotes" }
            $items.Add($tok[$i].v); $i++
            if ($i -lt $tok.Count -and $tok[$i].k -eq ',') { $i++ }
            elseif ($i -lt $tok.Count -and $tok[$i].k -ne ']') { throw "$key list needs a comma between lines" }
        }
        $vals[$key] = $items
    }
    $folders = @(); $words = @()
    if ($vals.ContainsKey('games')) {
        if ($vals['games'].Count -gt $script:MaxGames) { throw "games has more than $script:MaxGames lines" }
        foreach ($f in $vals['games']) {
            $n = ConvertTo-GameFolder $f
            $shown = ($f -replace '[\p{C}]', '?'); if ($shown.Length -gt 80) { $shown = $shown.Substring(0, 80) }
            if ($n -notmatch '^[a-z]:\\.') { throw "'$shown' is not a full folder path with a drive letter" }
            $parts = $n.Substring(3).Split('\')
            if ($parts.Count -lt 2 -or $parts[0] -eq 'windows' -or ($parts[0] -eq 'users' -and $parts.Count -lt 3)) { throw "'$shown' is not the folder of one game" }
            if (@($n.Split('\') | Where-Object { $_ -eq '' -or $_ -eq '.' -or $_ -eq '..' }).Count -gt 0 -or $n.IndexOfAny([char[]]'*?') -ge 0) { throw "'$shown' has '.', '..', a wildcard or an empty part" }
            $folders += $n
        }
    }
    if ($vals.ContainsKey('not_games')) {
        if ($vals['not_games'].Count -gt $script:MaxWords) { throw "not_games has more than $script:MaxWords lines" }
        foreach ($w in $vals['not_games']) {
            $w = $w.Trim().ToLowerInvariant()
            if ($w.Length -lt 4 -or $w.IndexOfAny([char[]]'\/.') -ge 0) { throw 'a not_games word must be at least four letters of a file name, with no folder and no dot' }
            $words += $w
        }
    }
    return @{ Folders = $folders; Words = $words }
}

# Reads one games file. List $null with no note when a USER file is absent (normal); a missing
# built-in file ($Builtin) and a path that is not a file get a note. Reads at most 64 KiB + 1 byte.
function Read-GamesFile([string]$Path, [switch]$Builtin) {
    if (-not $Path) { return @{ List = $null; Note = $null } }
    $fix = if ($Builtin) { 'Restore crates/hideout-appwatch/games.toml from git; until then only the library patterns and your own file are used.' } else { 'Fix the file or delete it, then restart the app.' }
    if (-not (Test-Path -LiteralPath $Path)) {
        if ($Builtin) { return @{ List = $null; Note = "The built-in games list is missing from this copy of the scripts ($Path); only the library patterns are used. Run them from a full checkout." } }
        return @{ List = $null; Note = $null }
    }
    try {
        if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { throw 'it is not a file' }
        $fs = [IO.File]::Open($Path, 'Open', 'Read', 'ReadWrite')
        try {
            $buf = New-Object byte[] ($script:MaxBytes + 1); $got = 0
            while ($got -lt $buf.Length) { $r = $fs.Read($buf, $got, $buf.Length - $got); if ($r -le 0) { break }; $got += $r }
        } finally { $fs.Dispose() }
        if ($got -gt $script:MaxBytes) { throw 'it is longer than 64 KiB' }
        $text = (New-Object Text.UTF8Encoding($false, $true)).GetString($buf, 0, $got).TrimStart([char]0xFEFF)
        return @{ List = (ConvertFrom-GamesToml $text); Note = $null }
    } catch {
        $why = ($_.Exception.Message -replace '^Exception calling.*?: "?', '').TrimEnd('"', '.', ' ')
        return @{ List = $null; Note = "The games list $Path isn't used: $why. $fix" }
    }
}

# Where the user's games.toml may be: the folder the installed app reads (LOCALAPPDATA\Hideout) ALWAYS,
# plus the HIDEOUT_CONFIG_DIR / HIDEOUT_HOME folders and any explicit one on top, never instead of it.
# Under the test hooks the defaults are skipped unless FOXGLOVE_OPS_GAMES_DISCOVER is set (so a test
# never reads the user's own file); an explicit folder always counts.
function Get-GamesHomes([string]$Explicit, [bool]$Hooked) {
    $h = @()
    if ($Explicit) { $h += $Explicit }
    if ($env:FOXGLOVE_OPS_GAMES_HOME) { $h += $env:FOXGLOVE_OPS_GAMES_HOME }
    if (-not $Hooked -or $env:FOXGLOVE_OPS_GAMES_DISCOVER) {
        if ($env:LOCALAPPDATA) { $h += (Join-Path $env:LOCALAPPDATA 'Hideout') }
        if ($env:HIDEOUT_CONFIG_DIR) { $h += $env:HIDEOUT_CONFIG_DIR }
        if ($env:HIDEOUT_HOME) { $h += $env:HIDEOUT_HOME }
    }
    return @($h | Where-Object { $_ } | ForEach-Object { try { [IO.Path]::GetFullPath($_).TrimEnd('\').ToLowerInvariant() } catch { $_ } } | Select-Object -Unique)
}

# The hub's list: built-in plus user. Notes holds a line for each file that could not be used.
# A bad user file leaves the built-in list; a bad built-in file leaves the user's alone.
function Get-HubGameList([string]$Built, [string[]]$Homes) {
    $notes = @(); $folders = @(); $words = @()
    $reads = @(Read-GamesFile $Built -Builtin) + @($Homes | Where-Object { $_ } | ForEach-Object { Read-GamesFile (Join-Path $_ 'games.toml') })
    foreach ($r in $reads) {
        if ($r.Note) { $notes += $r.Note }
        if ($r.List) { $folders += $r.List.Folders; $words += $r.List.Words }
    }
    return @{ Folders = @($folders | Select-Object -Unique); Words = @($words | Select-Object -Unique); Notes = $notes }
}

# The hub's rule for one exe path (games.rs is_game).
function Test-HubGame($Hub, [string]$Path) {
    if (-not $Path) { return $false }
    $p = ConvertTo-GameFolder $Path
    $file = $p.Substring($p.LastIndexOf('\') + 1)
    foreach ($w in $Hub.Words) { if ($file.Contains($w)) { return $false } }
    foreach ($f in $Hub.Folders) {
        if ($p.Length -gt $f.Length -and $p.StartsWith($f, [StringComparison]::Ordinal) -and $p[$f.Length] -eq '\') { return $true }
    }
    return $false
}

# The one decision: a game process (held) or a measured load at/over the threshold (busy), else $null.
# Returns the reason line, starting `held:` or `busy:`.
function Get-GameReason {
    param($List, [string[]]$Paths, $GpuUtil, $CpuUtil, $Hub)
    $pattern = ($List.libraryPatterns -join '|')
    foreach ($p in $Paths) {
        $hit = ($Hub -and (Test-HubGame $Hub $p)) -or ($p -and ($p -match $pattern) -and ($p.Substring($p.LastIndexOf('\') + 1) -notmatch $List.notGamesNamePattern) -and ($p -notmatch $List.notGamesFolderPattern))
        if ($hit) { return "held: game running ($($p.Substring($p.LastIndexOf('\') + 1)))" }
    }
    # Load while the local LLM runs is its own work (compute:local-llm-eligible), not a game or a busy PC.
    # A game process is still caught above; only the bare GPU/CPU-percent signal is ignored here.
    $llm = $List.localLlmPattern
    if ($llm -and (@($Paths | Where-Object { $_ -and ($_ -match $llm) }).Count -gt 0)) { return $null }
    return (Get-BusyState $GpuUtil $CpuUtil (Get-BusyThresholds $List)).Busy
}

function Get-RealPaths {
    foreach ($p in (Get-Process -ErrorAction SilentlyContinue)) { try { $p.Path } catch {} }
}

if ($MyInvocation.InvocationName -ne '.') {
    $list = Get-Content -Raw -Encoding UTF8 $ListFile | ConvertFrom-Json
    $hooked = Test-BusyHooks
    $hubExe = Resolve-HubExePath $HideoutExe $hooked
    $hubReply = Get-HubGamingReply $hubExe 3 $hooked
    if ($hubReply.State -eq 'on') {
        # `on (you turned it on)`, `on (Escape from Tarkov is running)`, or later `on (PC busy: GPU 62%)`: worded, not decided, here.
        $inner = if ($hubReply.Text -match '^on \((.*)\)\s*$') { $Matches[1] } else { '' }
        $line = if ($inner -match '^PC busy:\s*(.+)$') { "busy: $($Matches[1])" } elseif ($inner) { "held: Gaming mode is on ($inner)" } else { 'held: Gaming mode is on' }
        if ($Reason) { Write-Output $line }
        if (-not $Quiet) { Write-Host "game-check: $line" }
        exit 3
    }
    # Exit 6: Hideout says it can't tell yet. Nothing is held for it; say so, and let the measured checks decide.
    if ($hubReply.Said -and -not $Quiet) { Write-Host "game-check: note: Hideout can't say whether a game runs right now ($($hubReply.Text)); the checks below decide." }
    $homes = Get-GamesHomes $HomeDir $hooked
    $hub = Get-HubGameList -Built $BuiltInFile -Homes $homes
    # A list that can't be used: on screen without -Quiet; for -Quiet callers one line in the note
    # file, which Stop-OpsJob (ops-common.ps1) adds to the summary line. Under the test hooks the
    # file is written only when the test sets its own FOXGLOVE_OPS_DIR.
    $noteFile = Join-Path $(if ($env:FOXGLOVE_OPS_DIR) { $env:FOXGLOVE_OPS_DIR } elseif ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'Foxglove\ops' } else { $PSScriptRoot }) 'game-check-note.txt'
    $writeNote = (-not $hooked) -or [bool]$env:FOXGLOVE_OPS_DIR
    if ($hub.Notes.Count) {
        if (-not $Quiet) { foreach ($n in $hub.Notes) { Write-Host "game-check: note: $n" } }
        elseif ($writeNote) { try { New-Item -ItemType Directory -Force (Split-Path $noteFile) | Out-Null; Set-Content -Encoding UTF8 $noteFile (($hub.Notes -join ' ') -replace '[\r\n]+', ' ') } catch {} }
    } elseif ($writeNote) { Remove-Item -LiteralPath $noteFile -ErrorAction SilentlyContinue }
    $paths = if ($hooked) { @($env:FOXGLOVE_OPS_GAME_PATHS -split ';' | Where-Object { $_ }) } else { @(Get-RealPaths) }
    $gpu = Get-GpuUtil
    $cpu = Get-CpuUtil
    $why = Get-GameReason -List $list -Paths $paths -GpuUtil $gpu -CpuUtil $cpu -Hub $hub
    if ($why) {
        if ($Reason) { Write-Output $why }
        if (-not $Quiet) { Write-Host "game-check: $why" }
        exit 3
    }
    if (-not $Quiet) {
        # Free. Say what was measured, and what could not be (never "0 %" for a failed read).
        $st = Get-BusyState $gpu $cpu (Get-BusyThresholds $list)
        $read = @(); if ($null -ne $gpu) { $read += "GPU $gpu%" }; if ($null -ne $cpu) { $read += "CPU $cpu%" }
        $line = 'free' + $(if ($read.Count) { ': ' + ($read -join ', ') } else { '' })
        if ($hubReply.Hint) { $line += ' (the keyboard game layer is on; it pauses nothing)' }
        Write-Host "game-check: $line"
        $um = Get-UnmeasuredWords $st.Unmeasured
        if ($um) { Write-Host "game-check: note: $um" }
    }
    exit 0
}
