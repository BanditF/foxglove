# MIT. Foxglove stall check (#1126): facts and the decision, no LLM, no GUI; the only network use is two bounded gh reads.
# Runs unattended from Task Scheduler (scripts\ops\register-stall-check.ps1) at below-normal
# priority with a hard time limit. Read-only apart from its own files in <Root>\worktrees\_tools:
#   stall-status.json  what is stalled, since when, the last check time, the facts, and `action`
#   stall-alarm.txt    the alarm lines, only while an alarm is confirmed (deleted when it clears)
#   stall-seen.json    written by stall-watch.ps1 (the Hub's watch): the last alarm it printed
#   stall-state.json   two-strikes memory (last rules, since-times, freeze-cleared time)
#   game-freeze.flag   if present (and no game runs) it is deleted and `action` is freeze_lifted
#   stall-test.flag    if present (and no game runs) it is deleted and `action` is a TEST alarm
# The one summary line also goes to ops\summary.log (ops-common.ps1).
#   powershell -File scripts\ops\stall-check.ps1 [-Root <folder that holds worktrees\>]
# Open PRs and the #90 queue come from gh (gh pr list --json, and the table rows of the #90 body),
# each with a 25 s limit; only if gh fails or answers nothing usable are worktrees\_tools\open-prs.json
# and user-queue-count.txt used, and only while fresher than -CacheMaxAgeMin. Without either,
# prs_known is false, which is never "quiet" (no rule b). -NoGh skips the gh calls (tests).
# Rules (see docs/ops-stall-check.md): a no progress >90 min while work exists (grace 60 min after
# a session start or a cleared freeze), b open non-draft PR idle >120 min with no cargo/rustc,
# c local job (hideout-fuzz, python) past 180 min, e C: free <50 GB, g a session (up to 12 h) or agent
# (up to 2 h) whose last reply is a usage-limit error, until 2 h after its limit resets (ages go by
# the message's time, not the file's). a, b, c are reported only on two runs in a row; e and g at once.
# A PR labelled needs-human, needs-decision or blocked waits on the user: it is not work and cannot be
# idle. llmster is a long-lived server, never work.
param(
    [string]$Repo = (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)),
    [string]$Root,            # default: the folder that holds worktrees\ (next to the main checkout)
    [string]$ToolsDir,        # default: <Root>\worktrees\_tools
    [string]$ProjectDir,      # Claude transcripts; default: ~\.claude\projects\<Root encoded>
    [string]$GitDir,          # the main checkout's .git; default: from -Repo
    [string]$PrFile, [string]$QueueFile,
    [int]$CacheMaxAgeMin = 180,
    [switch]$NoGh,
    [string]$GhRepo = 'BanditF/foxglove',
    [string]$ExcludeTranscriptPrefix = '59de466b',   # the Hub's transcript never counts as work
    # Test hooks (window-free tests): a JSON array of {name,minutes}, and free GB on C:.
    [string]$JobsJson, [double]$FreeGB = -1,
    [int]$TimeLimitSec = 120
)

# The decision, pure: facts and state in, action out. $Facts: game_running, freeze_flag,
# test_flag, free_gb, prs (number, draft, waiting, idle_min), prs_known, jobs (name, minutes), any_min,
# grace_active, limits (who, text).
# $State: last_rules (array), since (hashtable rule -> iso time).
function Get-QueueCount([string]$body) {
    @($body -split "`n" | Where-Object { $_ -match '^\|\s*[A-Z]{1,3}\s*\|' -and $_ -notmatch '^\|\s*#\s*\|' }).Count
}

function Get-StallDecision {
    param($Facts, $State, [datetime]$Now)
    $st = @{ last_rules = @($State.last_rules); since = @{}; freeze_cleared_at = $State.freeze_cleared_at }
    if ($State.since) { foreach ($k in @($State.since.Keys)) { $st.since[$k] = $State.since[$k] } }
    $out = @{ action = 'none'; rules = @(); lines = @(); stalled = @(); strikes = @{}; state = $st }
    if ($Facts.game_running) { return $out }   # the user is gaming: work is held by design, stay silent
    if ($Facts.freeze_flag) { $st.freeze_cleared_at = $Now.ToString('o'); $out.action = 'freeze_lifted'; return $out }
    if ($Facts.test_flag) {   # a test of the whole path; the two-strikes memory is left as it was
        $out.action = 'alarm'; $out.rules = @('test')
        $out.lines = @("TEST ALARM $($Now.ToString('HH:mm:ss')), nothing is stalled. Hub: send the user one push notification saying the stall alarm test arrived.")
        return $out
    }

    $prs = @($Facts.prs | Where-Object { $_ -and -not $_.waiting }); $any = $Facts.any_min
    $jobs = @($Facts.jobs | Where-Object { $_ -and $_.name -ne 'llmster' })
    $cargo = @($jobs | Where-Object { $_.name -in 'cargo', 'rustc' }).Count -gt 0
    $hasWork = (@($prs | Where-Object { -not $_.draft }).Count -gt 0) -or $jobs.Count -gt 0
    if (-not $Facts.prs_known) { $hasWork = $true }   # unknown PR state is never "quiet"
    $found = [ordered]@{}   # rule -> line
    if (-not $Facts.grace_active -and $hasWork -and $null -ne $any -and $any -gt 90) { $found['a'] = "a: work exists but nothing has progressed for $any min" }
    foreach ($p in $prs) {
        if (-not $p.draft -and $p.idle_min -gt 120 -and -not $cargo) { $found['b'] = "b: PR #$($p.number) idle $($p.idle_min) min with no build running" }
    }
    $over = @($jobs | Where-Object { $_.name -in 'hideout-fuzz', 'python' -and $_.minutes -gt 180 })
    if ($over.Count) { $found['c'] = "c: local job past 3 h: $((($over | ForEach-Object { $_.name }) -join ', '))" }
    if ($Facts.free_gb -lt 50) { $found['e'] = "e: C: has $($Facts.free_gb) GB free" }
    $limits = @($Facts.limits | Where-Object { $_ })
    if ($limits.Count) { $found['g'] = "g: stopped on a usage limit: $((($limits | Select-Object -First 4 | ForEach-Object { "$($_.who) ($($_.text))" }) -join '; '))$(if ($limits.Count -gt 4) { " and $($limits.Count - 4) more" })" }

    $newSince = @{}
    foreach ($r in @($found.Keys)) {
        $out.strikes[$r] = if (@($State.last_rules) -contains $r) { 2 } else { 1 }
        $newSince[$r] = if ($r -eq 'a') { $Now.AddMinutes(-$any).ToString('o') } elseif ($st.since[$r]) { $st.since[$r] } else { $Now.ToString('o') }
        $confirmed = ($r -in 'e', 'g') -or $out.strikes[$r] -ge 2
        $out.stalled += [ordered]@{ rule = $r; what = $found[$r]; since = $newSince[$r]; confirmed = $confirmed }
        if ($confirmed) { $out.rules += $r; $out.lines += $found[$r] }
    }
    $st.since = $newSince
    $st.last_rules = @($found.Keys)
    if ($out.rules.Count) { $out.action = 'alarm' }
    $out
}

# Minutes since a time, or $null.
function Get-MinSince($t, [datetime]$Now) { if ($t) { [int]($Now - $t).TotalMinutes } else { $null } }

# The folder that holds worktrees\: from a worktree (<root>\worktrees\<name>) or the main checkout
# (<root>\foxglove). The parent's name is checked first, so a stray worktrees\worktrees\ cannot win.
function Find-StallRoot([string]$RepoDir) {
    $p = Split-Path $RepoDir -Parent
    if ((Split-Path $p -Leaf) -eq 'worktrees') { return Split-Path $p -Parent }
    if (Test-Path (Join-Path $p 'worktrees')) { return $p }
    Split-Path $p -Parent
}

# A transcript record's own time as local time, or $null.
function Get-RecordTime($o) {
    $v = $o.timestamp
    if ($v -is [datetime]) { return $v.ToLocalTime() }
    $d = [DateTimeOffset]::MinValue
    if ($v -and [DateTimeOffset]::TryParse("$v", [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::AssumeUniversal, [ref]$d)) { return $d.LocalDateTime }
    $null
}

# When a limit record's limit resets (local time), or $null if it cannot be told. quotaLimits.resetsAt
# (epoch seconds) is exact; else the text ("resets 4am", "resets Nov 30, 4:30pm (Zone)") is read as
# the first such time after $At. The text is in the PC's own zone, so the zone name is not read.
function Get-LimitReset($o, [string]$Text, [datetime]$At) {
    $epoch = [long]0
    if ([long]::TryParse("$($o.quotaLimits.resetsAt)", [ref]$epoch) -and $epoch -gt 0) {
        try { return [DateTimeOffset]::FromUnixTimeSeconds($epoch).LocalDateTime } catch {}
    }
    if ($Text -notmatch 'resets (?:(?<mon>[A-Za-z]{3}) (?<day>\d{1,2}),? (?:at )?)?(?<h>\d{1,2})(?::(?<min>\d\d))? ?(?<ap>[ap]m)\b') { return $null }
    $h = [int]$Matches['h']; $min = [int]$Matches['min']
    if ($h -lt 1 -or $h -gt 12 -or $min -gt 59) { return $null }
    $h = ($h % 12) + $(if ($Matches['ap'] -eq 'pm') { 12 } else { 0 })
    $date = $At.Date
    $dated = [bool]$Matches['mon']
    if ($dated -and -not [datetime]::TryParseExact("$($Matches['mon']) $($Matches['day']) $($At.Year)", 'MMM d yyyy', [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::None, [ref]$date)) { return $null }
    $reset = $date.AddHours($h).AddMinutes($min)
    if ($reset -le $At) { $reset = if ($dated) { $reset.AddYears(1) } else { $reset.AddDays(1) } }
    $reset
}

# The first -Count lines of a transcript, or with -Tail the last, reading only the bytes needed
# (Get-Content -Tail took 44 s on one 2 MB file with very long lines). The file is opened shared: a
# session may be appending, and a half-written last line is returned as it stands. Lines are cut at
# newline bytes, which never occur inside a UTF-8 character, and decoded only after that. A tail
# never returns a partial first line. No line is dropped for being long; only past -MaxBytes does
# `capped` come back true: a head then holds the cut text, a tail the lines after the first newline
# inside the limit (so a line starting exactly at the limit is dropped too, and a final line longer
# than the limit leaves none). `failed` is true when the file could not be read (locked, denied, gone,
# cut short while being read, out of memory); an empty file is not a failure.
function Read-TranscriptLines {
    param([string]$Path, [int]$Count, [switch]$Tail, [int]$ChunkBytes = 65536, [long]$MaxBytes = 64MB)
    $none = @{ lines = [string[]]@(); capped = $false; failed = $false }
    $failed = @{ lines = [string[]]@(); capped = $false; failed = $true }
    $fs = $null
    try {
        $fs = New-Object IO.FileStream -ArgumentList $Path, ([IO.FileMode]::Open), ([IO.FileAccess]::Read), ([IO.FileShare]'ReadWrite, Delete') -ErrorAction Stop
        $len = $fs.Length
        $chunks = New-Object 'Collections.Generic.List[byte[]]'
        $read = [long]0; $found = 0; $from = 0; $done = $false
        while (-not $done -and $read -lt $len -and $read -lt $MaxBytes) {
            $n = [int][Math]::Min([Math]::Min([long]$ChunkBytes, [long]($len - $read)), [long]($MaxBytes - $read))
            $buf = New-Object byte[] $n
            if ($Tail) { $null = $fs.Seek($len - $read - $n, [IO.SeekOrigin]::Begin) }
            $got = 0
            while ($got -lt $n) { $r = $fs.Read($buf, $got, $n - $got); if ($r -le 0) { return $failed }; $got += $r }
            if ($Tail) {
                # Backwards to the Count-th newline, not counting the one that ends the final line.
                $i = if ($read -eq 0 -and $buf[$n - 1] -eq 10) { $n - 2 } else { $n - 1 }
                while ($i -ge 0) {
                    $i = [Array]::LastIndexOf($buf, [byte]10, $i)
                    if ($i -lt 0) { break }
                    if (++$found -ge $Count) { $from = $i + 1; $done = $true; break }
                    $i--
                }
                $chunks.Insert(0, $buf)
            } else {
                $i = 0
                while ($i -lt $n) {
                    $i = [Array]::IndexOf($buf, [byte]10, $i)
                    if ($i -lt 0) { break }
                    $i++
                    if (++$found -ge $Count) { $done = $true; break }
                }
                $chunks.Add($buf)
            }
            $read += $n
        }
        if ($read -eq 0) { return $none }
        $capped = -not $done -and $read -lt $len
        $all = New-Object IO.MemoryStream
        for ($c = 0; $c -lt $chunks.Count; $c++) {
            $skip = if ($c -eq 0) { $from } else { 0 }
            $all.Write($chunks[$c], $skip, $chunks[$c].Length - $skip)
        }
        $text = [Text.Encoding]::UTF8.GetString($all.ToArray())
        if ($Tail -and $capped) {   # the oldest piece starts in the middle of a line
            $cut = $text.IndexOf([char]10)
            $text = if ($cut -ge 0) { $text.Substring($cut + 1) } else { '' }
        }
        if ($text.Length -and $text[0] -eq [char]0xFEFF) { $text = $text.Substring(1) }
        if ($text.Length -eq 0) { return @{ lines = [string[]]@(); capped = $capped; failed = $false } }
        foreach ($end in "`n", "`r") { if ($text.EndsWith($end)) { $text = $text.Substring(0, $text.Length - 1) } }
        $lines = [string[]]($text -split "\r?\n")
        if (-not $Tail -and $lines.Count -gt $Count) { $lines = [string[]]$lines[0..($Count - 1)] }
        @{ lines = $lines; capped = $capped; failed = $false }
    } catch { $failed }
    finally { if ($fs) { $fs.Dispose() } }
}

# A transcript's last lines in, the limit message out if its newest reply or prompt is a usage-limit
# error that is still current, else $null. Only fixed-shape text leaves here (it goes into the Hub's
# alarm). Current: the message is younger than -MaxAgeHours and its reset time (if it can be told)
# is less than 2 h past: a session sits idle after its reset until someone continues it, so an hourly
# check must still see it. Both go by the message's own time, never the file's: metadata lines
# appended later move the mtime. A record without a timestamp takes the nearest earlier line's, and
# only if no line has one, -FileTime.
function Get-LimitStop([string[]]$Tail, [datetime]$Now = (Get-Date), [datetime]$FileTime = $Now, [double]$MaxAgeHours = 12) {
    for ($i = $Tail.Count - 1; $i -ge 0; $i--) {
        if ($Tail[$i] -notmatch '"type":"(assistant|user)"') { continue }
        try { $o = $Tail[$i] | ConvertFrom-Json } catch { return $null }
        if ($o.type -notin 'assistant', 'user') { continue }
        if ($o.type -ne 'assistant' -or -not $o.isApiErrorMessage) { return $null }
        $t = "$(@($o.message.content)[0].text)"
        if ($t -notmatch "hit your ([A-Za-z0-9.-]+ ){0,3}limit") { return $null }
        $m = $Matches[0]
        $at = Get-RecordTime $o
        for ($j = $i - 1; $null -eq $at -and $j -ge 0; $j--) {
            if ($Tail[$j] -match '"timestamp":"') { try { $at = Get-RecordTime ($Tail[$j] | ConvertFrom-Json) } catch {} }
        }
        if ($null -eq $at) { $at = $FileTime }
        if (($Now - $at).TotalHours -ge $MaxAgeHours) { return $null }
        $reset = Get-LimitReset $o $t $at
        if ($null -ne $reset -and $Now -ge $reset.AddHours(2)) { return $null }
        if ($t -match 'resets ([A-Za-z0-9 :,]{1,30})') { $m += ", resets $($Matches[1].Trim())" }
        return $m
    }
    $null
}

if ($MyInvocation.InvocationName -eq '.') { return }   # dot-sourced by the tests: functions only

. (Join-Path $PSScriptRoot 'ops-common.ps1')
Start-OpsJob -Name 'stall-check' -TimeLimitSec $TimeLimitSec -SkipGameCheck   # below normal, watchdog; the game state is a fact here, not a reason to skip
$ErrorActionPreference = 'SilentlyContinue'

$now = Get-Date
if (-not $Root) { $Root = Find-StallRoot $Repo }
if (-not $ToolsDir) { $ToolsDir = Join-Path $Root 'worktrees\_tools' }
if (-not (Test-Path $ToolsDir)) { New-Item -ItemType Directory -Force $ToolsDir | Out-Null }
if (-not $ProjectDir) { $ProjectDir = Join-Path $env:USERPROFILE (".claude\projects\" + ($Root -replace '[:\\/]', '-')) }
if (-not $GitDir) { $GitDir = (& git -C $Repo rev-parse --path-format=absolute --git-common-dir 2>$null) }
if (-not $PrFile) { $PrFile = Join-Path $ToolsDir 'open-prs.json' }
if (-not $QueueFile) { $QueueFile = Join-Path $ToolsDir 'user-queue-count.txt' }
$statePath = Join-Path $ToolsDir 'stall-state.json'
$flagPath = Join-Path $ToolsDir 'game-freeze.flag'
$testPath = Join-Path $ToolsDir 'stall-test.flag'

# State: JSON on disk, a hashtable in memory.
$state = @{ last_rules = @(); since = @{}; freeze_cleared_at = $null }
if (Test-Path $statePath) {
    try {
        $s = Get-Content -Raw -Encoding UTF8 $statePath | ConvertFrom-Json
        $state.last_rules = @($s.last_rules); $state.freeze_cleared_at = $s.freeze_cleared_at
        if ($s.since) { foreach ($p in $s.since.PSObject.Properties) { $state.since[$p.Name] = $p.Value } }
    } catch {}
}

$facts = [ordered]@{ at = $now.ToUniversalTime().ToString('u') }
& (Join-Path $PSScriptRoot 'game-check.ps1') -Quiet
$facts.game_running = ($LASTEXITCODE -eq 3)
$facts.freeze_flag = (Test-Path $flagPath)
$facts.test_flag = (Test-Path $testPath)

# Jobs: what actually runs (the Hub and stall-check never count).
if ($JobsJson) { $jobs = @($JobsJson | ConvertFrom-Json | ForEach-Object { $_ }) }
else {
    # Long-lived by design, never a stuck job: the installed Thicket hub (python under Programs\Thicket) and
    # On-call's bounded idle waiters (worktrees\_tools\oncall-*when-idle*.py, each with its own time limit).
    $skip = @{}
    Get-CimInstance Win32_Process -Filter "name like 'python%'" -ErrorAction SilentlyContinue | Where-Object {
        $_.ExecutablePath -like '*\Programs\Thicket\*' -or $_.CommandLine -match 'thicket(\.exe)?"?\s+hub' -or $_.CommandLine -match 'oncall-[\w-]*when-idle[\w-]*\.py'
    } | ForEach-Object { $skip[[int]$_.ProcessId] = $true }
    $jobs = @(Get-Process cargo, rustc, hideout-fuzz, python, llmster -ErrorAction SilentlyContinue | Where-Object { -not $skip[$_.Id] } |
        ForEach-Object { [pscustomobject]@{ name = $_.ProcessName; minutes = (Get-MinSince $_.StartTime $now) } })
}
$facts.jobs = @($jobs)
$freeGb = if ($FreeGB -ge 0) { $FreeGB } else { [int]((Get-PSDrive C).Free / 1GB) }
$facts.disk = [ordered]@{ c_free_gb = $freeGb; low = ($freeGb -lt 50) }

# PRs and the queue count: gh first (bounded), cache files only if gh fails.
function Get-FreshFile($path) { if ((Test-Path $path) -and ((Get-MinSince (Get-Item $path).LastWriteTime $now) -le $CacheMaxAgeMin)) { $path } }
function Invoke-GhBounded([string[]]$GhArgs) {
    if ($NoGh -or -not (Get-Command gh -ErrorAction SilentlyContinue)) { return $null }
    try {
        $j = Start-Job -ScriptBlock { param($a) $o = & gh @a 2>$null; if ($LASTEXITCODE -eq 0) { $o -join "`n" } } -ArgumentList (, $GhArgs)
        if (Wait-Job $j -Timeout 25) { $r = Receive-Job $j } else { $r = $null }
        Remove-Job $j -Force -ErrorAction SilentlyContinue
        return $r
    } catch { return $null }
}
$prs = @(); $prsKnown = $false
$ghPrs = Invoke-GhBounded @('pr', 'list', '--repo', $GhRepo, '--state', 'open', '--limit', '100', '--json', 'number,title,updatedAt,isDraft,labels')
if ($ghPrs) { try { $prs = @($ghPrs | ConvertFrom-Json | ForEach-Object { $_ }); $prsKnown = $true } catch { $prs = @() } }
if (-not $prsKnown) {
    $pf = Get-FreshFile $PrFile
    if ($pf) {
        try { $prs = @((Get-Content -Raw -Encoding UTF8 $pf | ConvertFrom-Json) | ForEach-Object { $_ }); $prsKnown = $true } catch { $prs = @() }
    }
}
$facts.prs_known = $prsKnown
$prRows = @($prs | ForEach-Object { [pscustomobject]@{ number = $_.number; draft = [bool]$_.isDraft
            waiting = [bool](@($_.labels | ForEach-Object { $_.name }) | Where-Object { $_ -in 'needs-human', 'needs-decision', 'blocked' })
            idle_min = [int]($now.ToUniversalTime() - ([datetime]$_.updatedAt).ToUniversalTime()).TotalMinutes } })
$facts.open_prs = $prRows
$queue = $null
$ghBody = Invoke-GhBounded @('issue', 'view', '90', '--repo', $GhRepo, '--json', 'body', '-q', '.body')
if ($ghBody) { $queue = Get-QueueCount $ghBody }
if ($null -eq $queue) { $qf = Get-FreshFile $QueueFile; if ($qf) { $queue = [int](Get-Content -Raw $qf).Trim() } }
$facts.user_queue_open_items = $queue

# Progress: minutes since the newest signal of work.
# Transcripts: this project's folder and its worktrees' folders (<name>-*), subagent files included.
$dirs = @($ProjectDir) + @(Get-ChildItem (Split-Path $ProjectDir -Parent) -Directory -Filter "$(Split-Path $ProjectDir -Leaf)-*" -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName })
$files = @($dirs | ForEach-Object { Get-ChildItem $_ -Filter *.jsonl -File -Recurse -ErrorAction SilentlyContinue })
# Only the files of the last 12 h are sorted and opened; older ones only if none of those is work.
$recentFrom = $now.AddHours(-12)
$recent = @($files | Where-Object { $_.LastWriteTime -gt $recentFrom } | Sort-Object LastWriteTime -Descending)
$stallRuns = @{}
function Test-StallRun($f) {
    if (-not $stallRuns.ContainsKey($f.FullName)) { $stallRuns[$f.FullName] = [bool](@((Read-TranscriptLines $f.FullName 5).lines) -match 'foxglove-stall-check|Foxglove stall check') }
    $stallRuns[$f.FullName]
}
$isHub = { $_.Name -like "$ExcludeTranscriptPrefix*" -or $_.FullName -like "*\$ExcludeTranscriptPrefix*\subagents\*" }
function Get-WorkFiles($Sorted) { $Sorted | Where-Object { -not (& $isHub) } | Select-Object -First 60 | Where-Object { -not (Test-StallRun $_) } }
$work = @(Get-WorkFiles $recent)
if (-not $work.Count) { $work = @(Get-WorkFiles @($files | Sort-Object LastWriteTime -Descending)) }
$sessionT = ($work | Select-Object -First 1).LastWriteTime
$newSession = $work | Where-Object { $_.Directory.Name -ne 'subagents' -and $_.CreationTime -gt $now.AddMinutes(-60) } | Select-Object -First 1
# Usage-limit stops (the Hub's included: it must be seen even though it never counts as work).
# Tails over the read limit or not read at all: either can hide a stop, so the summary line says so
# and is not `ok`.
$script:cutTails = 0; $script:unreadTails = 0
$limits = @($recent | Select-Object -First 80 | Where-Object { -not (Test-StallRun $_) } | ForEach-Object {
        $read = Read-TranscriptLines $_.FullName 40 -Tail
        if ($read.capped) { $script:cutTails++ }
        if ($read.failed) { $script:unreadTails++ }
        $tail = @($read.lines)
        $isAgent = $_.FullName -like '*\subagents\*'
        # A stopped agent never moves again, so it is reported for a shorter time.
        $hit = Get-LimitStop $tail -Now $now -FileTime $_.LastWriteTime -MaxAgeHours $(if ($isAgent) { 2 } else { 12 })
        if ($hit) {
            $id = $_.BaseName -replace '^agent-', ''; $id = $id.Substring(0, [Math]::Min(8, $id.Length))
            $who = if ($isAgent) { "agent $id" } else { "session $id" }
            $title = $tail | Where-Object { $_ -match '^\{"type":"custom-title","customTitle":"([^"\\]{1,60})"' } | Select-Object -Last 1
            if ($title -and $title -match '"customTitle":"([^"\\]{1,60})"') { $who += " '$($Matches[1] -replace '[^\w :()&,.#-]', '')'" }
            [pscustomobject]@{ who = $who; text = $hit }
        }
    })
$facts.limits = $limits
$facts.cut_tails = $script:cutTails
$facts.unread_tails = $script:unreadTails
$commitT = (Get-ChildItem (Join-Path $GitDir 'worktrees\*\index'), (Join-Path $GitDir 'index'), (Join-Path $GitDir 'logs\HEAD') -File -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1).LastWriteTime
$prMin = if ($prRows.Count) { ($prRows | Measure-Object -Property idle_min -Minimum).Minimum } else { $null }
$cands = @((Get-MinSince $sessionT $now), (Get-MinSince $commitT $now), $prMin) | Where-Object { $null -ne $_ }
$any = if ($cands.Count) { ($cands | Measure-Object -Minimum).Minimum } else { $null }
$facts.progress = [ordered]@{ session_min = (Get-MinSince $sessionT $now); commit_min = (Get-MinSince $commitT $now); pr_update_min = $prMin; any_min = $any }

# Grace: a session started in the last 60 min, or the freeze flag cleared in the last 60 min.
$grace = [ordered]@{ active = $false; why = '' }
$fc = if ($state.freeze_cleared_at) { [datetime]$state.freeze_cleared_at } else { $null }
if ($newSession) { $grace.active = $true; $grace.why = 'a session started in the last 60 min' }
elseif ($fc -and (Get-MinSince $fc $now) -lt 60) { $grace.active = $true; $grace.why = 'the game freeze cleared in the last 60 min' }
$facts.grace = $grace

$d = Get-StallDecision -Now $now -State $state -Facts @{
    game_running = $facts.game_running; freeze_flag = $facts.freeze_flag; test_flag = $facts.test_flag; free_gb = $freeGb; prs = $prRows; prs_known = $prsKnown
    jobs = $jobs; any_min = $any; grace_active = $grace.active; limits = $limits
}
if ($d.action -eq 'freeze_lifted') { Remove-Item $flagPath -ErrorAction SilentlyContinue }
if ($d.rules -contains 'test') { Remove-Item $testPath -ErrorAction SilentlyContinue }

$facts.strikes = $d.strikes
$facts.alarm = [ordered]@{ confirmed = ($d.action -eq 'alarm'); rules = @($d.rules); lines = @($d.lines) }
# The head of the file: what is stalled, since when, and when this was last checked.
$status = [ordered]@{ last_check = $now.ToString('o'); stalled = @($d.stalled); action = $d.action }
foreach ($k in $facts.Keys) { $status[$k] = $facts[$k] }

$json = $status | ConvertTo-Json -Depth 6
$d.state | ConvertTo-Json -Depth 4 | Set-Content $statePath -Encoding UTF8
$json | Set-Content (Join-Path $ToolsDir 'stall-status.json') -Encoding UTF8
$alarmPath = Join-Path $ToolsDir 'stall-alarm.txt'
if ($d.action -eq 'alarm') { ($d.lines -join "`n") | Set-Content $alarmPath -Encoding UTF8 } elseif (Test-Path $alarmPath) { Remove-Item $alarmPath -ErrorAction SilentlyContinue }
Write-Output $json
$partial = ''
if ($script:cutTails) { $partial += ", $($script:cutTails) transcript tail(s) over the read limit" }
if ($script:unreadTails) { $partial += ", $($script:unreadTails) transcript tail(s) not read" }
Stop-OpsJob -Status $(if ($partial) { 'partial' } else { 'ok' }) -Text "action $($d.action), $(@($d.stalled).Count) stalled$partial"
