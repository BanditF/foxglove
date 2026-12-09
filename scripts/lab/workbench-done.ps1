# MIT. The Workbench "done" check (A3 S6; review\workbench\a3-workbench-service-plan.md, "Done"): in a scratch Hideout
# profile (HIDEOUT_CONFIG_DIR), the north star end to end: open the Workbench, start a conversation on the local route,
# an edit with approval, Undo, restart and resume, then delete forever removes it, including Claude's copy.
#
# Every step that needs the real engine, the GPU (LM Studio) or a window is ON-CALL ONLY. This script never runs one
# by default: with no switch it is a DRY RUN that checks the files (window-free), then prints the steps and what to
# check after each. The checks between On-call's steps (-Check) only read files.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\lab\workbench-done.ps1 `
#       -HideoutExe <lab hideout.exe> -WorkbenchExe <hideout-workbench.exe> -EngineInstall <folder of the pinned engine>
#       DRY RUN (default): the window-free checks, the plan and the On-call steps. Writes nothing, starts nothing.
#   ... -Prepare     writes the scratch profile only (no process started): <Scratch>\bin\hideout.exe with
#                    apps\workbench\ beside it (the shipped files, as scripts\ops\deploy-hideout.ps1 places them),
#                    <Scratch>\hub (HIDEOUT_CONFIG_DIR), workbench.toml with engine_install, <Scratch>\project\hello.txt.
#   ... -Launch      ON-CALL ONLY (FOXGLOVE_APP_OK=1, no game): -Prepare, then starts the guard, outside this shell's
#                    job and hidden, which starts the lab hub (`hideout.exe --lab`, a window) on the scratch profile.
#   -Check <sent|card|allowed|undone|resumed|deleted>   after each On-call step: reads the scratch files, PASS/FAIL.
#   -Restart         ON-CALL ONLY: asks the lab hub to quit through its tray item (lab control); the guard starts it again.
#   -RestartApp      ON-CALL ONLY: stops the scratch's own hideout-workbench (exact name, its path in the scratch).
#   -Down [-Clean]   asks the lab hub to quit; the guard then puts things back. -Clean deletes the scratch folder.
#
# Processes: the only ones this script or its guard ever stops are named exactly foxglove or hideout-workbench, and
# only a copy whose file is inside the scratch folder (Stop-ScratchProcess); the lab hub is asked to quit through its own
# tray item, never killed. Abort: the guard runs on its own with a time limit (-TimeLimitMin, default 90). When the
# lab hub ends for any reason, or the limit passes, it stops the scratch's hideout-workbench, then starts again, to the
# tray, each app of the user's (foxglove or hideout, recorded at -Launch) that is no longer running, never a lab
# build. What it did is added to %LOCALAPPDATA%\Foxglove\lab-restore.log and <Scratch>\guard.log.
#
# Isolation: HIDEOUT_CONFIG_DIR = <Scratch>\hub for the lab hub and its apps only (the Workbench keeps its store in
# <Scratch>\hub\workbench); a scratch inside the user's Hideout folders is refused; the user's
# %LOCALAPPDATA%\Hideout\workbench is only read, to show it never heard of the lab's conversation.
# Exit codes: 0 PASS, 1 FAIL, 2 BLOCKED (an input is missing or a switch is not given; nothing failed).
param(
    [string]$HideoutExe,
    [string]$WorkbenchExe,
    [string]$EngineInstall,
    [string]$Scratch,
    [switch]$Prepare,
    [switch]$Launch,
    [ValidateSet('', 'sent', 'card', 'allowed', 'undone', 'resumed', 'deleted')][string]$Check = '',
    [switch]$Restart,
    [switch]$RestartApp,
    [switch]$Down,
    [switch]$Clean,
    [switch]$Guard,
    [int]$TimeLimitMin = 90,
    [string]$EngineSpec                 # tests only: another engine.toml to read the pins from
)
$ErrorActionPreference = 'Stop'
$script:Repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. (Join-Path $script:Repo 'scripts\ops\deploy-hideout-common.ps1')   # Get-ShippedApps, Install-File, Start-Hidden, Invoke-Bounded

$script:LabMark = 'hideout-build: lab-switches=on'
$script:FoxgloveLabMark = 'foxglove-build: lab=on'
$script:EngineToml = if ($EngineSpec) { $EngineSpec } else { Join-Path $script:Repo 'crates\hideout-acp\engines\claude-agent-acp\engine.toml' }
# The only process names this script may stop, and only a copy inside the scratch folder.
$script:StoppableNames = @('foxglove', 'hideout-workbench')
$script:Hello = "hello from the lab`r`n"

# ---- pure helpers (window-free tests: scripts\lab\test-workbench-done.ps1) ------------------------------------------

function Get-DefaultScratch { Join-Path $script:Repo 'lab-reports\workbench-done' }

# The scratch folder as an absolute path; refused when it is (or is inside) one of the user's own Hideout folders.
function Resolve-Scratch([string]$Requested, $Env = $null) {
    $get = { param($k) if ($Env) { $Env[$k] } else { [Environment]::GetEnvironmentVariable($k) } }
    $s = if ($Requested) { $Requested } else { Get-DefaultScratch }
    if ($s -notmatch '^[A-Za-z]:[\\/]') { throw "-Scratch must be an absolute local path: $s" }
    $s = [IO.Path]::GetFullPath($s).TrimEnd('\')
    foreach ($base in (& $get 'LOCALAPPDATA'), (& $get 'APPDATA')) {
        if (-not $base) { continue }
        foreach ($r in (Join-Path $base 'Hideout'), (Join-Path $base 'Programs\Hideout'), (Join-Path $base 'Foxglove')) {
            $r = [IO.Path]::GetFullPath($r).TrimEnd('\')
            if ($s -ieq $r -or $s.StartsWith($r + '\', [StringComparison]::OrdinalIgnoreCase)) { throw "refusing -Scratch '$s': it is the user's own folder $r" }
        }
    }
    $s
}

function Get-Layout([string]$S) {
    $bin = Join-Path $S 'bin'
    @{ Scratch = $S; Bin = $bin; Hub = (Join-Path $S 'hub'); Data = (Join-Path $S 'hub\workbench'); Project = (Join-Path $S 'project')
       Hello = (Join-Path $S 'project\hello.txt'); HubExe = (Join-Path $bin 'hideout.exe'); State = (Join-Path $S 'state.json')
       Report = (Join-Path $S 'report.txt'); HubPid = (Join-Path $S 'lab-hub.pid'); GuardPid = (Join-Path $S 'guard.pid')
       RestartFlag = (Join-Path $S 'restart.flag'); DownFlag = (Join-Path $S 'down.flag'); GuardLog = (Join-Path $S 'guard.log') }
}

function Test-BytesHold([string]$Path, [string]$Text) {
    try { $b = [IO.File]::ReadAllBytes($Path) } catch { return $false }
    [Text.Encoding]::GetEncoding(28591).GetString($b).Contains($Text)
}

function Get-Sha([string]$Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

# The engine's pins from engine.toml: @{ path = sha256 } of every [[files]] entry.
function Get-EnginePins([string]$Toml = $script:EngineToml) {
    $pins = [ordered]@{}
    $text = Get-Content -Raw -Encoding UTF8 -LiteralPath $Toml
    foreach ($m in [regex]::Matches($text, '(?ms)^\[\[files\]\]\s*\r?\npath\s*=\s*"([^"]+)"\s*\r?\nsha256\s*=\s*"([0-9a-f]{64})"')) {
        $pins[$m.Groups[1].Value.ToLowerInvariant()] = $m.Groups[2].Value
    }
    $pins
}

# Problems with an engine folder against its pins (exactly the pinned files, each with its digest); empty = good.
function Test-EngineInstall([string]$Folder, $Pins) {
    $out = @()
    if (-not $Pins.Count) { return @('engine.toml pins no files') }
    if (-not (Test-Path -LiteralPath $Folder -PathType Container)) { return @("no folder at $Folder") }
    $root = [IO.Path]::GetFullPath($Folder).TrimEnd('\') + '\'
    $found = @(Get-ChildItem -LiteralPath $Folder -Recurse -Force -File | ForEach-Object { $_.FullName.Substring($root.Length).Replace('\', '/').ToLowerInvariant() })
    foreach ($f in $found) { if (-not $Pins.Contains($f)) { $out += "a file with no pin: $f (the engine refuses to start beside it)" } }
    foreach ($p in $Pins.Keys) {
        $file = Join-Path $Folder $p
        if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { $out += "missing: $p" }
        elseif ((Get-Sha $file) -ne $Pins[$p]) { $out += "differs from its pin: $p" }
    }
    $out
}

# A TOML literal string (single quotes): no quote or line break inside, so a Windows path is written as it is.
function ConvertTo-TomlLiteral([string]$Text) {
    if ($Text -match "['\r\n]") { throw "this path can't be written as a TOML literal string: $Text" }
    "'$Text'"
}

# Whether the user's own Workbench folder knows conversation $Id (its list or its transcript): the lab must never
# write there. Read only; the user's own Workbench may change its folder meanwhile, so only this id counts.
function Test-UserStoreHas([string]$Folder, [string]$Id) {
    if (-not $Id) { return $false }
    if (Test-Path -LiteralPath (Join-Path $Folder "transcripts\$Id.jsonl")) { return $true }
    $idx = Join-Path $Folder 'conversations.json'
    (Test-Path -LiteralPath $idx) -and ((Get-Content -Raw -LiteralPath $idx) -match [regex]::Escape($Id))
}

function Read-Jsonl([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return @() }
    @(Get-Content -LiteralPath $Path -Encoding UTF8 | Where-Object { $_.Trim() } | ForEach-Object {
        try { $_ | ConvertFrom-Json } catch { $null } } | Where-Object { $_ })
}

function Read-Index([string]$Data) {
    $p = Join-Path $Data 'conversations.json'
    if (-not (Test-Path -LiteralPath $p)) { return $null }
    Get-Content -Raw -Encoding UTF8 -LiteralPath $p | ConvertFrom-Json
}

# The engine's project folder name for a folder (hideout-acp forget::project_key, short paths only).
function Get-ProjectKey([string]$Folder) {
    $k = -join ($Folder.ToCharArray() | ForEach-Object { if ($_ -match '[A-Za-z0-9]') { $_ } else { '-' } })
    if ($k.Length -gt 200) { return $null }   # long keys carry a hash; the check then looks for the session file only
    $k
}

# The names Workbench rows have in the lab hub: one per registered app whose manifest says name = "Workbench".
function Get-WorkbenchRows([string]$Hub) {
    $inv = Join-Path $Hub 'inventory.json'
    if (-not (Test-Path -LiteralPath $inv)) { return @() }
    $j = Get-Content -Raw -Encoding UTF8 -LiteralPath $inv | ConvertFrom-Json
    if (-not $j.modules) { return @() }
    @(foreach ($p in $j.modules.PSObject.Properties) {
        $mf = Join-Path $Hub "modules\$($p.Name)\$($p.Value.version)\module.toml"
        if ((Test-Path -LiteralPath $mf) -and ((Get-Content -Raw -Encoding UTF8 -LiteralPath $mf) -match '(?m)^name\s*=\s*"Workbench"\s*$')) { $p.Name }
    })
}

# The checks between On-call's steps. $L = Get-Layout, $St = the state written at -Prepare. Returns @(@{Ok; Text}).
function Invoke-StepCheck([string]$Step, $L, $St) {
    $r = New-Object System.Collections.ArrayList
    function Row([bool]$ok, [string]$text) { [void]$r.Add(@{ Ok = $ok; Text = $text }) }
    $idx = Read-Index $L.Data
    $hello = if (Test-Path -LiteralPath $L.Hello) { Get-Sha $L.Hello } else { $null }
    $convs = @(if ($idx) { $idx.conversations })
    $c = $convs | Select-Object -First 1
    $id = if ($St.conversation) { $St.conversation } elseif ($c) { $c.id } else { $null }
    $tr = @(if ($id) { Read-Jsonl (Join-Path $L.Data "transcripts\$id.jsonl") })
    $journal = @(if ($id) { Read-Jsonl (Join-Path $L.Data "undo\$id\journal.jsonl") })
    if ($id) { Row (-not (Test-UserStoreHas $St.userStore $id)) "the user's own Workbench folder ($($St.userStore)) doesn't know this conversation" }
    $copies = @($journal | Where-Object { $_.kind -eq 'copy' -and $_.path -and ([IO.Path]::GetFullPath($_.path) -ieq $L.Hello) })
    switch ($Step) {
        'sent' {
            Row ((Get-WorkbenchRows $L.Hub).Count -eq 1) 'the lab hub has exactly one app named Workbench'
            Row ($convs.Count -eq 1) "the store holds one conversation (found $($convs.Count))"
            if ($c) {
                Row ([IO.Path]::GetFullPath($c.folder).TrimEnd('\') -ieq $L.Project) "its folder is $($L.Project)"
                Row ($c.route -eq 'local') 'it runs on the local route'
                Row ([bool]$c.session) "Claude gave it a session (the engine started): $($c.session)"
            }
            $kinds = @($tr | ForEach-Object { $_.kind })
            Row ($kinds -contains 'prompt') 'the transcript holds the message'
            $op = [array]::IndexOf($kinds, 'opened'); $up = [array]::IndexOf($kinds, 'update')
            Row ($op -ge 0 -and ($up -lt 0 -or $op -lt $up)) "'opened' comes before Claude's first update"
        }
        'card' {
            Row ($copies.Count -ge 1 -and ($copies | Where-Object { $_.source -eq 'card' })) "Undo's journal took a copy of hello.txt when the card came (source card)"
            $cc = $copies | Where-Object { $_.source -eq 'card' } | Select-Object -Last 1
            if ($cc) {
                $before = Join-Path $L.Data "undo\$id\$($cc.seq).before"
                Row ((Test-Path -LiteralPath $before) -and (Get-Sha $before) -eq $St.helloSha) "$($cc.seq).before equals hello.txt as it was, byte for byte"
            }
            Row ($hello -eq $St.helloSha) 'hello.txt is unchanged while the card waits'
        }
        'allowed' {
            Row ($hello -and $hello -ne $St.helloSha) 'hello.txt changed after Allow'
            $seqs = @($copies | ForEach-Object { $_.seq })
            Row (@($journal | Where-Object { $_.kind -eq 'after' -and $seqs -contains $_.seq }).Count -ge 1) "the journal marked Claude's version ('after')"
        }
        'undone' {
            Row ($hello -eq $St.helloSha) 'hello.txt is back to how it was, byte for byte'
            Row (@($tr | Where-Object { $_.kind -eq 'undo' }).Count -ge 1) "the transcript has the 'undo' line"
            Row (@($journal | Where-Object { $_.kind -eq 'undo' }).Count -ge 1) "the journal has the 'undo' line"
        }
        'resumed' {
            Row ($c -and $c.session -and $c.session -eq $St.session) "the conversation kept its session across the restart ($($St.session))"
            $opened = @($tr | Where-Object { $_.kind -eq 'opened' })
            Row ($opened.Count -ge 2 -and @($opened | Select-Object -Skip 1 | Where-Object { $_.session -eq $St.session -and $_.how -in 'resume', 'load' }).Count -ge 1) 'after the restart the same session was resumed (or loaded)'
            Row (@($tr | Where-Object { $_.kind -eq 'note' }).Count -eq 1) 'Claude was told about the Undo once (one note line)'
            $kinds = @($tr | ForEach-Object { $_.kind })
            $lastPrompt = [array]::LastIndexOf($kinds, 'prompt')
            $ends = @(for ($i = $lastPrompt + 1; $i -lt $tr.Count; $i++) { if ($tr[$i].kind -eq 'turn_end') { $tr[$i] } })
            Row ($ends.Count -ge 1 -and $ends[-1].stop -notin 'failed', 'interrupted') 'the message after the restart got a finished reply'
        }
        'deleted' {
            Row (-not ($convs | Where-Object { $_.id -eq $id })) 'the conversation is gone from the list'
            Row (-not @(if ($idx) { $idx.pending_forget }).Count) 'nothing is left to clean up (pending_forget is empty)'
            Row (-not (Test-Path -LiteralPath (Join-Path $L.Data "transcripts\$id.jsonl"))) 'its transcript is gone'
            Row (-not (Test-Path -LiteralPath (Join-Path $L.Data "undo\$id"))) "Undo's copies are gone"
            $eng = Join-Path $L.Data 'engine\claude-agent'
            $left = @(if ($St.session -and (Test-Path -LiteralPath $eng)) { Get-ChildItem -LiteralPath $eng -Recurse -Force | Where-Object { $_.Name -like "*$($St.session)*" } | ForEach-Object FullName })
            Row (-not $left.Count) "Claude's copy is gone: nothing under $eng names the session"
            $key = Get-ProjectKey $L.Project
            if ($key) { Row (-not (Test-Path -LiteralPath (Join-Path $eng "projects\$key"))) "Claude's project folder for $($L.Project) is gone" }
            Row ([bool]$hello) 'hello.txt in the project folder stays'
        }
    }
    , $r
}

# The steps, in order. On-call-only ones say so; every check line is a -Check this script runs.
function Get-Checklist($L, [string]$Me) {
    $c = "powershell -NoProfile -ExecutionPolicy Bypass -File $Me -Scratch `"$($L.Scratch)`""
    @(
        'STEPS (ON-CALL ONLY = needs the real engine, the GPU or a window; this script never runs those by default):',
        "  0. $c -HideoutExe <lab hideout.exe> -WorkbenchExe <hideout-workbench.exe> -EngineInstall <engine folder> -Prepare",
        '     Writes the scratch profile only.',
        "  1. ON-CALL ONLY (FOXGLOVE_APP_OK=1, no game): $c -Launch",
        "     LM Studio's server must answer on 127.0.0.1:1234 (a lab hub starts no local services): start it with lms if not.",
        '  2. ON-CALL ONLY (window): in the lab hub, Found on this PC: Add Workbench, then Allow. The ribbon has one Workbench row.',
        "     Open it, New conversation, Choose folder... (the button) $($L.Project), then send: Change the first line of hello.txt to say hello from Claude.",
        "     Then: $c -Check sent",
        '  3. ON-CALL ONLY (real engine): wait for the card that asks to edit hello.txt. Do not answer yet.',
        "     Then: $c -Check card",
        '  4. ON-CALL ONLY (window): press Allow.',
        "     Then: $c -Check allowed",
        '  5. ON-CALL ONLY (window): press Undo under the step.',
        "     Then: $c -Check undone",
        "  6. ON-CALL ONLY: $c -Restart   (the lab hub quits through its tray item; the guard starts it again)",
        '     Open the Workbench and the conversation; it reads as before. Send: What does hello.txt say now?',
        "     Then: $c -Check resumed",
        '  7. ON-CALL ONLY (window): on the conversation''s row press Delete, then Delete forever.',
        "     Then: $c -Check deleted",
        "  8. $c -Down -Clean   (the lab hub quits; the guard puts the user's apps back; the scratch folder goes)",
        'If a run is cut off: the guard ends the lab within the time limit; read %LOCALAPPDATA%\Foxglove\lab-restore.log.'
    )
}

# ---- actions ------------------------------------------------------------------------------------------------------

function Write-Log([string]$L_GuardLog, [string]$Line) {
    $t = '{0} workbench-done: {1}' -f (Get-Date -Format s), $Line
    foreach ($f in $L_GuardLog, (Join-Path $env:LOCALAPPDATA 'Foxglove\lab-restore.log')) {
        if (-not $f) { continue }
        try { $null = New-Item -ItemType Directory -Force (Split-Path -Parent $f); Add-Content -Encoding UTF8 -LiteralPath $f -Value $t } catch {}
    }
    Write-Host $t
}

# Stops processes named exactly $Name (foxglove or hideout-workbench only) whose file is inside the scratch folder.
function Stop-ScratchProcess([string]$Name, [string]$S, [string]$Log) {
    if ($script:StoppableNames -notcontains $Name) { throw "this script never stops a process named $Name" }
    $inside = [IO.Path]::GetFullPath($S).TrimEnd('\') + '\'
    foreach ($p in @(Get-Process -Name $Name -ErrorAction SilentlyContinue)) {
        $path = try { $p.Path } catch { $null }
        if (-not $path -or -not $path.StartsWith($inside, [StringComparison]::OrdinalIgnoreCase)) { continue }
        Write-Log $Log "stopping the scratch's $Name (pid $($p.Id), $path)"
        try { Stop-Process -Id $p.Id -Force -ErrorAction Stop; $null = $p.WaitForExit(10000) } catch { Write-Log $Log "could not stop pid $($p.Id): $($_.Exception.Message)" }
    }
}

# The user's own apps running now (read only): processes named exactly foxglove or hideout, outside the scratch.
function Get-UserApps([string]$S) {
    $inside = [IO.Path]::GetFullPath($S).TrimEnd('\') + '\'
    @(foreach ($n in 'foxglove', 'hideout') {
        foreach ($p in @(Get-Process -Name $n -ErrorAction SilentlyContinue)) {
            $path = try { $p.Path } catch { $null }
            if ($path -and -not $path.StartsWith($inside, [StringComparison]::OrdinalIgnoreCase)) { [pscustomobject]@{ name = $n; path = $path } }
        }
    }) | Sort-Object path -Unique
}

# Starts again, to the tray, each recorded app of the user's that no longer runs; never a lab build. Lab variables are
# cleared first, so the user's app reads its own folders.
function Restore-UserApps($Apps, [string]$Log) {
    foreach ($k in 'HIDEOUT_LAB', 'HIDEOUT_CONFIG_DIR', 'HIDEOUT_HOME', 'FOXGLOVE_CONFIG_DIR') { Remove-Item "Env:$k" -ErrorAction SilentlyContinue }
    foreach ($a in @($Apps)) {
        if (-not $a -or -not $a.path) { continue }
        $running = @(Get-Process -Name $a.name -ErrorAction SilentlyContinue | Where-Object { try { $_.Path -ieq $a.path } catch { $false } }).Count
        if ($running) { continue }
        if ((Test-BytesHold $a.path $script:LabMark) -or (Test-BytesHold $a.path $script:FoxgloveLabMark)) { Write-Log $Log "not starting $($a.path): it is a lab build. Start your own from the Start menu."; continue }
        if (-not (Test-Path -LiteralPath $a.path)) { Write-Log $Log "not starting $($a.path): the file is gone"; continue }
        Write-Log $Log "starting the user's $($a.name) again, to the tray: $($a.path)"
        try { $null = Start-Hidden -File $a.path -Arguments @('--tray') -WorkDir (Split-Path -Parent $a.path) } catch { Write-Log $Log "could not start it: $($_.Exception.Message)" }
    }
}

function Set-LabEnv($L) {
    $env:HIDEOUT_LAB = '1'; $env:HIDEOUT_CONFIG_DIR = $L.Hub
    foreach ($k in 'HIDEOUT_HOME', 'FOXGLOVE_CONFIG_DIR') { Remove-Item "Env:$k" -ErrorAction SilentlyContinue }
}

# Asks the lab hub on the scratch profile to quit through its tray item (lab control). Never kills it.
function Request-HubQuit($L) {
    Set-LabEnv $L
    $r = Invoke-Bounded -File $L.HubExe -Arguments @('--lab-do', 'menu-pick', 'Quit Hideout') -TimeoutSec 30
    "$($r.Out)$($r.Err)".Trim()
}

function Get-LivePid([string]$File, [string]$ExpectPath) {
    if (-not (Test-Path -LiteralPath $File)) { return $null }
    $id = [int]((Get-Content -LiteralPath $File -Raw).Trim() -split '\s+')[0]
    $p = Get-Process -Id $id -ErrorAction SilentlyContinue
    if (-not $p) { return $null }
    if ($ExpectPath) { $path = try { $p.Path } catch { $null }; if ($path -ine $ExpectPath) { return $null } }
    $p
}

function Read-State($L) { if (Test-Path -LiteralPath $L.State) { Get-Content -Raw -Encoding UTF8 -LiteralPath $L.State | ConvertFrom-Json } else { $null } }
function Save-State($L, $St) { ($St | ConvertTo-Json -Depth 5) | Set-Content -Encoding UTF8 -LiteralPath $L.State }

# The guard (hidden, outside the caller's job): starts the lab hub, starts it again on -Restart, and puts things back.
function Invoke-Guard($L) {
    $st = Read-State $L
    Set-Content -LiteralPath $L.GuardPid -Value $PID
    try { (Get-Process -Id $PID).PriorityClass = 'BelowNormal' } catch {}
    $deadline = (Get-Date).AddMinutes([Math]::Max(1, [Math]::Min($TimeLimitMin, 240)))
    Write-Log $L.GuardLog "guard up (pid $PID), time limit $TimeLimitMin min"
    while ($true) {
        Set-LabEnv $L
        $hub = Start-Hidden -File $L.HubExe -Arguments @('--lab') -WorkDir $L.Bin
        Set-Content -LiteralPath $L.HubPid -Value "$($hub.Id)"
        Write-Log $L.GuardLog "lab hub started (pid $($hub.Id)) on $($L.Hub)"
        $ms = [int][Math]::Max(1000, ($deadline - (Get-Date)).TotalMilliseconds)
        if (-not $hub.WaitForExit($ms)) {
            Write-Log $L.GuardLog 'time limit reached: asking the lab hub to quit'
            Write-Log $L.GuardLog (Request-HubQuit $L)
            if (-not $hub.WaitForExit(60000)) { Write-Log $L.GuardLog "the lab hub (pid $($hub.Id)) did not quit; On-call: quit it from its tray (Quit Hideout). Nothing else is stopped." }
            break
        }
        if ((Test-Path -LiteralPath $L.RestartFlag) -and -not (Test-Path -LiteralPath $L.DownFlag) -and (Get-Date) -lt $deadline) {
            Remove-Item -LiteralPath $L.RestartFlag -Force
            Write-Log $L.GuardLog 'the lab hub quit for a restart: starting it again'
            Start-Sleep -Seconds 2
            continue
        }
        break
    }
    Remove-Item -LiteralPath $L.HubPid, $L.RestartFlag, $L.DownFlag -Force -ErrorAction SilentlyContinue
    Stop-ScratchProcess 'hideout-workbench' $L.Scratch $L.GuardLog
    Restore-UserApps $st.userApps $L.GuardLog
    Write-Log $L.GuardLog 'guard done: the lab hub ended; the user''s apps are as they were'
    Remove-Item -LiteralPath $L.GuardPid -Force -ErrorAction SilentlyContinue
}

# Starts the guard outside this shell's job (WMI), hidden, so it outlives the shell and a cut-off run.
function Start-Guard($L, [string]$Me) {
    $cmd = 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File {0} -Guard -Scratch {1} -TimeLimitMin {2}' -f `
        (ConvertTo-ArgText $Me), (ConvertTo-ArgText $L.Scratch), $TimeLimitMin
    $startup = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{ ShowWindow = [uint16]0 }
    $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $cmd; CurrentDirectory = $L.Scratch; ProcessStartupInformation = $startup }
    if ($r.ReturnValue -ne 0) { throw "the guard did not start (Win32_Process.Create returned $($r.ReturnValue))" }
    $r.ProcessId
}

# ---- main ---------------------------------------------------------------------------------------------------------

function Invoke-Main {
    [Console]::OutputEncoding = [Text.Encoding]::UTF8
    $me = $PSCommandPath
    $S = Resolve-Scratch $Scratch
    $L = Get-Layout $S
    if ($Guard) { Invoke-Guard $L; return 0 }

    if ($Check) {
        $st = Read-State $L
        if (-not $st) { Write-Host "BLOCKED: no scratch profile at $S (run -Prepare first)"; return 2 }
        $rows = Invoke-StepCheck $Check $L $st
        if ($Check -eq 'sent') {
            $c = (Read-Index $L.Data).conversations | Select-Object -First 1
            if ($c) { $st | Add-Member -Force conversation $c.id; $st | Add-Member -Force session $c.session; Save-State $L $st }
        }
        $fail = @($rows | Where-Object { -not $_.Ok }).Count
        $lines = @($rows | ForEach-Object { '{0} {1}' -f $(if ($_.Ok) { 'ok  ' } else { 'FAIL' }), $_.Text })
        $lines += "-Check $Check : $(if ($fail) { "FAIL ($fail)" } else { 'PASS' })"
        $lines | ForEach-Object { Write-Host $_ }
        Add-Content -Encoding UTF8 -LiteralPath $L.Report -Value (@("== $(Get-Date -Format s) -Check $Check") + $lines)
        return $(if ($fail) { 1 } else { 0 })
    }

    if ($Down) {
        $guard = Get-LivePid $L.GuardPid $null
        $hub = Get-LivePid $L.HubPid $L.HubExe
        if ($hub) {
            Set-Content -LiteralPath $L.DownFlag -Value 'down'
            Write-Host "asking the lab hub (pid $($hub.Id)) to quit: $(Request-HubQuit $L)"
            if (-not $hub.WaitForExit(60000)) { Write-Host "BLOCKED: the lab hub did not quit; quit it from its tray (Quit Hideout), then run -Down again."; return 2 }
        }
        if ($guard) { $null = $guard.WaitForExit(60000) }
        else {
            $st = Read-State $L
            Stop-ScratchProcess 'hideout-workbench' $S $L.GuardLog
            if ($st) { Restore-UserApps $st.userApps $L.GuardLog }
        }
        if ($Clean -and (Test-Path -LiteralPath $L.State)) {
            if (Get-LivePid $L.HubPid $L.HubExe) { Write-Host 'BLOCKED: the lab hub still runs; the scratch folder is kept'; return 2 }
            Remove-Item -LiteralPath $S -Recurse -Force
            Write-Host "deleted $S"
        }
        Write-Host 'down: PASS'
        return 0
    }

    if ($Restart -or $RestartApp) {
        if ($env:FOXGLOVE_APP_OK -ne '1') { Write-Host 'BLOCKED: ON-CALL ONLY (set FOXGLOVE_APP_OK=1)'; return 2 }
        if ($RestartApp) { Stop-ScratchProcess 'hideout-workbench' $S $L.GuardLog; Write-Host 'the Workbench app stopped; opening its page starts it again'; return 0 }
        $hub = Get-LivePid $L.HubPid $L.HubExe
        if (-not $hub -or -not (Get-LivePid $L.GuardPid $null)) { Write-Host 'BLOCKED: no lab hub with its guard runs for this scratch (run -Launch)'; return 2 }
        Set-Content -LiteralPath $L.RestartFlag -Value 'restart'
        Write-Host "asking the lab hub to quit: $(Request-HubQuit $L)"
        if (-not $hub.WaitForExit(60000)) { Remove-Item -LiteralPath $L.RestartFlag -Force -ErrorAction SilentlyContinue; Write-Host 'BLOCKED: the lab hub did not quit; answer its question or quit it from its tray, then run -Restart again'; return 2 }
        foreach ($i in 1..30) { if ((Get-LivePid $L.HubPid $L.HubExe)) { break }; Start-Sleep -Seconds 1 }
        $new = Get-LivePid $L.HubPid $L.HubExe
        Write-Host $(if ($new) { "the lab hub runs again (pid $($new.Id))" } else { 'the lab hub did not come back; read ' + $L.GuardLog })
        return $(if ($new) { 0 } else { 1 })
    }

    # Dry run, -Prepare and -Launch share the window-free checks.
    $problems = @(); $blocked = @()
    $app = Get-ShippedApps | Where-Object { $_.Folder -eq 'workbench' }
    if (-not $HideoutExe) { $blocked += '-HideoutExe: a lab build of hideout.exe (cargo build -p hideout, through scripts\build-slot.ps1)' }
    elseif (-not (Test-Path -LiteralPath $HideoutExe -PathType Leaf)) { $blocked += "-HideoutExe not found: $HideoutExe" }
    elseif (-not (Test-BytesHold $HideoutExe $script:LabMark)) { $problems += "$HideoutExe is not a lab build (no '$($script:LabMark)'): the installed build ignores HIDEOUT_CONFIG_DIR and would use the user's own folder" }
    else { Write-Host "ok   lab hub: $HideoutExe" }
    if (-not $WorkbenchExe) { $blocked += "-WorkbenchExe: $($app.Program) (cargo build --release --manifest-path $($app.Workspace) -p $($app.Crate))" }
    elseif (-not (Test-Path -LiteralPath $WorkbenchExe -PathType Leaf)) { $blocked += "-WorkbenchExe not found: $WorkbenchExe" }
    elseif ((Split-Path -Leaf $WorkbenchExe) -ne $app.Program -or -not (Test-AppMark $WorkbenchExe $app.Mark)) { $problems += "$WorkbenchExe is not $($app.Program) with its mark '$($app.Mark)'" }
    else { Write-Host "ok   Workbench: $WorkbenchExe" }
    $mf = Get-Content -Raw -Encoding UTF8 -LiteralPath $app.Manifest
    if ($mf -notmatch '(?m)^id = "hideout\.workbench"\r?$' -or $mf -notmatch ('(?m)^run = \["' + [regex]::Escape($app.Program) + '"\]\r?$')) { $problems += "$($app.Manifest) is not the Workbench's manifest" }
    else { Write-Host "ok   manifest: $($app.Manifest)" }
    if (-not $EngineInstall) { $blocked += '-EngineInstall: the folder holding the pinned Claude Agent files (third-party\claude-agent-acp\0.115.1\x64)' }
    else {
        $eng = @(Test-EngineInstall $EngineInstall (Get-EnginePins))
        if ($eng.Count) { $problems += @($eng | ForEach-Object { "engine: $_" }) } else { Write-Host "ok   engine: $EngineInstall holds exactly its pinned files" }
    }
    Write-Host "ok   scratch: $S (HIDEOUT_CONFIG_DIR = $($L.Hub))"
    $hubNow = Get-LivePid $L.HubPid $L.HubExe

    if (-not ($Prepare -or $Launch)) {
        Write-Host ''
        Write-Host 'DRY RUN: nothing was written or started.'
        Get-Checklist $L $me | ForEach-Object { Write-Host $_ }
        foreach ($b in $blocked) { Write-Host "BLOCKED: give $b" }
        foreach ($p in $problems) { Write-Host "FAIL: $p" }
        return $(if ($problems.Count) { 1 } elseif ($blocked.Count) { 2 } else { 0 })
    }
    if ($problems.Count -or $blocked.Count) {
        foreach ($b in $blocked) { Write-Host "BLOCKED: give $b" }
        foreach ($p in $problems) { Write-Host "FAIL: $p" }
        return $(if ($problems.Count) { 1 } else { 2 })
    }
    if ($hubNow) { Write-Host "BLOCKED: a lab hub already runs on this scratch (pid $($hubNow.Id)); run -Down first"; return 2 }
    if ($Launch) {
        if ($env:FOXGLOVE_APP_OK -ne '1') { Write-Host 'BLOCKED: -Launch is ON-CALL ONLY: it opens the lab hub''s window (set FOXGLOVE_APP_OK=1)'; return 2 }
        & (Join-Path $script:Repo 'scripts\ops\game-check.ps1') -Quiet
        if ($LASTEXITCODE -eq 3) { Write-Host 'BLOCKED: a game runs; the lab waits'; return 2 }
    }

    # -Prepare (and the start of -Launch): the scratch profile, files only.
    foreach ($d in $L.Bin, $L.Hub, $L.Data, $L.Project) { $null = New-Item -ItemType Directory -Force $d }
    Install-File ([IO.Path]::GetFullPath($HideoutExe)) $L.HubExe
    $at = Get-AppPlace @{ Root = $L.Bin } $app
    Install-File ([IO.Path]::GetFullPath($WorkbenchExe)) $at.Program
    Install-File $app.Manifest $at.Manifest
    $engine = [IO.Path]::GetFullPath($EngineInstall).TrimEnd('\')
    Set-Content -Encoding UTF8 -LiteralPath (Join-Path $L.Data 'workbench.toml') -Value @(
        '# The lab "done" check (scripts\lab\workbench-done.ps1): the pinned engine, placed by On-call.',
        ('engine_install = ' + (ConvertTo-TomlLiteral $engine)))
    $st = Read-State $L
    if (-not $st -or -not (Test-Path -LiteralPath $L.Hello)) {
        [IO.File]::WriteAllText($L.Hello, $script:Hello)
        $userStore = Join-Path $env:LOCALAPPDATA 'Hideout\workbench'
        $st = [pscustomobject]@{ created = (Get-Date -Format s); helloSha = (Get-Sha $L.Hello); userStore = $userStore
                                 conversation = $null; session = $null; userApps = @() }
    }
    Save-State $L $st
    Write-Host "prepared: $S (bin with apps\workbench, hub, workbench.toml, project\hello.txt)"
    if (-not $Launch) { Write-Host 'next (ON-CALL ONLY): -Launch'; return 0 }

    $st.userApps = @(Get-UserApps $S)
    Save-State $L $st
    Write-Host "the user's apps now: $(if ($st.userApps.Count) { ($st.userApps | ForEach-Object path) -join ', ' } else { 'none' })"
    $gp = Start-Guard $L $me
    Write-Host "guard started (pid $gp, hidden, limit $TimeLimitMin min); it starts the lab hub"
    foreach ($i in 1..30) { if (Get-LivePid $L.HubPid $L.HubExe) { break }; Start-Sleep -Seconds 1 }
    $hub = Get-LivePid $L.HubPid $L.HubExe
    if (-not $hub) { Write-Host "FAIL: the lab hub did not start; read $($L.GuardLog)"; return 1 }
    $lm = try { (Invoke-WebRequest -UseBasicParsing -TimeoutSec 3 'http://127.0.0.1:1234/api/v1/models').StatusCode -eq 200 } catch { $false }
    Write-Host "lab hub runs (pid $($hub.Id)). LM Studio's server: $(if ($lm) { 'answers' } else { 'does not answer: start it with lms (a lab hub starts no local services)' })"
    Get-Checklist $L $me | Select-Object -Skip 4 | ForEach-Object { Write-Host $_ }
    0
}

if ($MyInvocation.InvocationName -ne '.') { exit (Invoke-Main) }
