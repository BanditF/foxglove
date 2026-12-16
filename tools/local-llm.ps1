<#
local-llm.ps1: one batch of rote text work on a local LM Studio model, then nothing stays resident.

  powershell -ExecutionPolicy Bypass -File tools\local-llm.ps1 `
      -PromptFile in.txt -OutFile out.txt [-Model qwen/qwen4-35b-a3b] [-System "..."] [-TimeoutSec 300]

  Several jobs in one batch: -PromptFile a.txt,b.txt -OutFile a.out,b.out (the same count).

How it works:
  - It refuses to run while a game is running (`held: game running (...)`) or the GPU/CPU is busy (`busy: GPU 62%`, the
    threshold in scripts\ops\games.json, shared with game-check.ps1), because the model takes the GPU's VRAM. Exit code 3.
    It then unloads nothing: a model it did not load is never its to unload (SD5).
  - It starts `lms server` only if it isn't already up, and loads the model with an idle TTL under its OWN
    identifier (env FOXGLOVE_LLM_IDENTIFIER from the queue, else local-llm-<pid>).
  - It takes the shared GPU lock (arete-gpu.lock) for the whole run, unless the queue that started it says
    it holds it (env FOXGLOVE_GPU_LOCK_HELD = the queue's pid, a process that is running). Exit 4: lock held.
  - It refuses while a Workbench model (hideout-workbench-*) is loaded. Exit 5.
  - A copy of the model someone else loaded is used as it is (env FOXGLOVE_LLM_USE_LOADED, or found in the list)
    and never unloaded. Only its own identifier is ever unloaded; never `unload --all`.
  - It POSTs each prompt to <server address>/v1/chat/completions under a hard timeout. The address and the lms.exe path
    are data, not code: tools\local-common.ps1 reads them from crates\hideout-workbench\runtimes\lm-studio.toml
    (env FOXGLOVE_LMS overrides the path). -ShowConfig prints both and exits, touching nothing else (#1832).
  - When the batch is done it unloads its own load, and stops the server only if it started it, nothing at
    all is loaded and the hub's record (local-services.json) doesn't say the hub started it.
  - Thinking is per job type, in data (tools\local-jobs.toml, found by -Task "local-queue:<type>"): rote types have it OFF.
    Off means "/no_think" at the top of the prompt (the Qwen3 model card's soft switch) AND chat_template_kwargs
    enable_thinking=false in the request (the card's hard switch); -NoThinkMethod soft|template picks one. -Think on|off and
    -MaxTokens beat the file. A job type may also set max_lines and max_line_chars: a reply over either gets the
    first line 'over the line limit: ...' (nothing is cut, no second run). A reply that ran into the token cap (finish_reason length) with no text left is reported
    as "no answer: thinking used the cap", writes no output file, and ends the run with exit code 6 (#1957).
  - The tokens used (prompt and completion) are appended to tools\local-llm-usage.csv, for measuring.

Rules (agent-rules-0.3.md): rote text only. Every output is a draft that a Claude agent checks
before it goes anywhere outward-facing. Never use the "heretic" or "abliterated" model variants.
#>
param(
    [string[]]$PromptFile,          # required unless -ShowConfig
    [string[]]$OutFile,             # required unless -ShowConfig
    [string]$Model,                 # default: the first Qwen of crates\hideout-workbench\models.toml (qwen4 since 2026-12-07; loads at --gpu max, 262K, FA + q8_0 KV)
    [string]$Fallback,              # used when the default fails to load; default: the next Qwen of models.toml
    [string]$System = "You are a careful technical writer. Be concise and factual. Do not invent details that are not in the input.",
    [int]$TimeoutSec = 300,
    [int]$MaxTokens = 2048,         # thinking + answer; the job type's value in tools\local-jobs.toml unless given here
    [ValidateSet('default', 'on', 'off')][string]$Think = 'default',   # default: the job type's `think` in tools\local-jobs.toml (by -Task)
    [ValidateSet('', 'soft', 'template', 'both')][string]$NoThinkMethod = '',   # how thinking is switched off; default: the file's
    [int]$Context = 262144,                   # qwen4: 28.1 GB VRAM, ~160 tok/s (2026-12-07); fallback loads at 32768
    [string]$Task = "unspecified",
    [int]$Ttl = 600,                # idle seconds before LM Studio unloads the model itself
    [switch]$KeepLoaded,            # leave model + server up for the TTL (digest pilot, approved 11/13)
    [switch]$ShowConfig             # print the resolved lms.exe path and server address, then exit 0 (nothing started, no game or GPU check)
)
$ErrorActionPreference = "Stop"
# #1832: the lms.exe path and the server address come from data (tools\local-common.ps1), not from this script.
$common = Join-Path $PSScriptRoot "local-common.ps1"
if (-not (Test-Path -LiteralPath $common)) { throw "tools\local-common.ps1 is missing next to local-llm.ps1 ($common)" }
. $common
$rt = Get-LmStudioRuntime
$defModel = Get-LocalDefaultModel
if (-not $Model) { $Model = $defModel.Model }
if (-not $PSBoundParameters.ContainsKey('Fallback')) { $Fallback = $defModel.Fallback }
$lms = $rt.Lms
$api = "$($rt.Address)/v1"
$usage = Join-Path $PSScriptRoot "local-llm-usage.csv"
# #1957: thinking and the token cap per job type (data), unless a switch says otherwise.
$jobSet = Get-LocalJobSettings $Task
$useThink = switch ($Think) { 'on' { $true } 'off' { $false } default { [bool]$jobSet.Think } }
$useMethod = if ($NoThinkMethod) { $NoThinkMethod } else { $jobSet.NoThinkMethod }
$useMax = if ($PSBoundParameters.ContainsKey('MaxTokens')) { $MaxTokens } else { $jobSet.MaxTokens }
if ($ShowConfig) { Write-Host "lms=$lms"; Write-Host "api=$api"; Write-Host "gpu_lock=$($rt.GpuLock)"; Write-Host "source=$($rt.Source)"; exit 0 }

if (-not $PromptFile -or -not $OutFile) { throw "PromptFile and OutFile are required" }
if ($PromptFile.Count -ne $OutFile.Count) { throw "PromptFile and OutFile need the same count" }
if ($Model -match "heretic|abliterated") { throw "that model variant is not allowed" }
# The model goes into the lms argument line: a plain model key only (no space or quote, so no extra lms flag).
if ($Model -notmatch '^[A-Za-z0-9._/:@-]{1,128}$') { throw "bad -Model: a model key is letters, digits and . _ / : @ - only" }
if ($Fallback -and $Fallback -notmatch '^[A-Za-z0-9._/:@-]{1,128}$') { throw "bad -Fallback: a model key is letters, digits and . _ / : @ - only" }
if (-not (Test-Path -LiteralPath $lms)) { throw "LM Studio CLI not found at $lms" }

# --- Game check: refuse if a game looks to be running, or the PC is busy (#1994). ---
# The busy threshold is the one in scripts\ops\games.json (gpuBusyPercent, cpuBusyPercent), compared by
# scripts\ops\busy-check.ps1, the same code and the same words as game-check.ps1. Same test hooks
# (FOXGLOVE_OPS_GAME_PATHS, FOXGLOVE_OPS_GPU_UTIL, FOXGLOVE_OPS_CPU_UTIL): with any set, no real process list, nvidia-smi or CPU read.
. (Join-Path $PSScriptRoot '..\scripts\ops\busy-check.ps1')
function Test-GameRunning {
    $libs = 'steamapps\\common', 'Epic Games', 'XboxGames','EA Games', 'Riot Games', 'Battle\.net', 'GOG Galaxy\\Games', 'Ubisoft Game Launcher\\games'
    $pattern = ($libs -join '|')
    # Always-on Steam tools that aren't games (Wallpaper Engine runs all day).
    $notGames = 'launcher|helper|crash|overlay|webhelper|wallpaper_engine|Steamworks Shared|SteamVR'
    if (Test-BusyHooks) {
        $hit = @($env:FOXGLOVE_OPS_GAME_PATHS -split ';' | Where-Object { $_ -and ($_ -match $pattern) -and ($_ -notmatch $notGames) }) | Select-Object -First 1
        if ($hit) { return "held: game running ($([IO.Path]::GetFileName($hit)))" }
    } else {
        $hit = Get-Process -ErrorAction SilentlyContinue | Where-Object {
            try { $_.Path -and ($_.Path -match $pattern) -and ($_.Path -notmatch $notGames) } catch { $false }
        } | Select-Object -First 1
        if ($hit) { return "held: game running ($($hit.ProcessName), $($hit.Path))" }
    }
    # -KeepLoaded: this run's own model load is the GPU/CPU load, so the bare load signal is not asked.
    if ($KeepLoaded) { return $null }
    $listFile = Join-Path $PSScriptRoot '..\scripts\ops\games.json'
    $list = try { Get-Content -Raw -Encoding UTF8 -LiteralPath $listFile | ConvertFrom-Json } catch { $null }
    $st = Get-BusyState (Get-GpuUtil) (Get-CpuUtil) (Get-BusyThresholds $list)
    if ($st.Unmeasured.Count) { Write-Host "local-llm: $(Get-UnmeasuredWords $st.Unmeasured)" }
    return $st.Busy
}
$why = Test-GameRunning
if ($why) {
    Write-Host "local-llm: refusing to run, $why"
    # SD5: nothing is unloaded here. This run has loaded nothing yet, and a model someone else loaded is not its to unload.
    exit 3
}

function Test-Server {
    try { Invoke-RestMethod "$api/models" -TimeoutSec 3 | Out-Null; return $true } catch { return $false }
}

# Scratch for the lms calls' output: unique per run, removed in the final finally below (also when a step throws).
$lmsOut = "$env:TEMP\local-llm-lms-$PID.out"
$lmsErr = "$env:TEMP\local-llm-lms-$PID.err"

# Native lms calls write status to stderr; under 5.1 that throws with Stop, so run them through
# Start-Process with a hard wait. Returns the exit code, or -1 on timeout (the process is killed).
function Invoke-Lms([string]$ArgLine, [int]$WaitSec = 60) {
    $p = Start-Process -FilePath $lms -ArgumentList $ArgLine -NoNewWindow -PassThru `
        -RedirectStandardOutput $lmsOut -RedirectStandardError $lmsErr
    $null = $p.Handle  # 5.1: ExitCode stays null unless the handle is read before exit
    if (-not $p.WaitForExit($WaitSec * 1000)) { try { $p.Kill() } catch {}; return -1 }
    $p.WaitForExit()
    return $p.ExitCode
}


# --- SD5: sharing the model server (the queue's rules, tools\local-queue.ps1) ---
$ownId = if ($env:FOXGLOVE_LLM_IDENTIFIER) { $env:FOXGLOVE_LLM_IDENTIFIER } else { "local-llm-$PID" }
if ($ownId -notmatch '^[A-Za-z0-9._-]{1,64}$') { throw "bad FOXGLOVE_LLM_IDENTIFIER" }
if ($env:FOXGLOVE_LLM_USE_LOADED -and $env:FOXGLOVE_LLM_USE_LOADED -notmatch '^[A-Za-z0-9._/-]{1,128}$') { throw "bad FOXGLOVE_LLM_USE_LOADED" }
$gpuLockPath = if ($env:FOXGLOVE_GPU_LOCK) { $env:FOXGLOVE_GPU_LOCK } else { $rt.GpuLock }

# What the server lists as loaded (`lms ps --json`): $null = no reading, else an array of @{ Id; Key }.
function Get-Loaded {
    if ((Invoke-Lms "ps --json" 30) -ne 0) { return $null }
    $t = Get-Content -Raw $lmsOut -ErrorAction SilentlyContinue
    if (-not $t -or $t.Trim() -notmatch '^\[') { return $null }
    try { $j = ConvertFrom-Json $t } catch { return $null }
    return ,@(foreach ($e in $j) { $k = [string]$e.modelKey; $i = if ($e.identifier) { [string]$e.identifier } else { $k }; if ($i) { @{ Id = $i; Key = $k } } })
}

# The GPU lock the Workbench takes: an exclusive lock on byte 0 of the file. One try, no wait.
function Enter-GpuLock {
    try {
        New-Item -ItemType Directory -Force (Split-Path -Parent $gpuLockPath) | Out-Null
        $fs = New-Object IO.FileStream($gpuLockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::ReadWrite)
        if ($fs.Length -eq 0) { $fs.WriteByte(0); $fs.Flush() }
        $fs.Lock(0, 1)
        try { [IO.File]::WriteAllText($gpuLockPath + '.holder', (@{ pid = $PID; purpose = 'local-llm'; since = (Get-Date -Format 'yyyy-MM-ddTHH:mm:ss') } | ConvertTo-Json -Compress)) } catch {}
        return $fs
    } catch { if ($fs) { $fs.Dispose() }; return $null }
}

# True when the hub's record says it started the model server for an app (or can't be read).
function Test-HubStartedServer {
    $hubHome = if ($env:HIDEOUT_CONFIG_DIR) { $env:HIDEOUT_CONFIG_DIR } elseif ($env:HIDEOUT_HOME) { $env:HIDEOUT_HOME } else { Join-Path $env:LOCALAPPDATA 'Hideout' }
    $rec = Join-Path $hubHome 'local-services.json'
    if (-not (Test-Path -LiteralPath $rec -PathType Leaf)) { return $false }
    try { foreach ($l in @((Get-Content -Raw -LiteralPath $rec | ConvertFrom-Json).started)) { if ($l.service -eq 'lm-studio') { return $true } }; return $false } catch { return $true }
}

# The lock: the queue's (a running process named in the variable) or this run's own.
$gpuLock = $null
$queuePid = 0
if ([int]::TryParse([string]$env:FOXGLOVE_GPU_LOCK_HELD, [ref]$queuePid) -and $queuePid -gt 0 -and (Get-Process -Id $queuePid -ErrorAction SilentlyContinue)) { } else {
    $gpuLock = Enter-GpuLock
    if (-not $gpuLock) { Write-Host "local-llm: another job has the GPU lock; not running"; exit 4 }
}

$startedServer = $false
$loaded = $false
$failed = $false
$capped = $false   # a reply that spent the whole cap thinking
$useId = $null   # someone else's load of the model: used as it is, never unloaded
try {
    if (-not (Test-Server)) {
        Invoke-Lms "server start" 60 | Out-Null
        $startedServer = $true
        $deadline = (Get-Date).AddSeconds(60)
        while (-not (Test-Server)) {
            if ((Get-Date) -gt $deadline) { throw "lms server did not come up within 60 s" }
            Start-Sleep -Milliseconds 500
        }
    }
    # What is loaded now, read under the lock. A Workbench model (hideout-workbench-*) is in use: stop. A model someone
    # else loaded is theirs: use it as it is when it is ours to ask for, never unload it. No reading: stop.
    $listed = Get-Loaded
    if ($null -eq $listed) { throw "couldn't tell what is loaded in the model server" }
    if (@($listed | Where-Object { $_.Id.StartsWith('hideout-workbench-', [StringComparison]::OrdinalIgnoreCase) }).Count) {
        Write-Host "local-llm: the Workbench is using the local model; not running"
        exit 5
    }
    if ($env:FOXGLOVE_LLM_USE_LOADED) { $useId = $env:FOXGLOVE_LLM_USE_LOADED }
    else { $same = @($listed | Where-Object { $_.Key -ieq $Model -or $_.Id -ieq $Model -or $_.Key.EndsWith("/$Model", [StringComparison]::OrdinalIgnoreCase) }) | Select-Object -First 1; if ($same) { $useId = $same.Id } }
    $reqModel = $ownId   # the name each request asks the server for
    if ($useId) { $reqModel = $useId }
    else {
        # Loading can be slow when the disk is busy (4m45s seen during cargo builds); cap it.
        $gpu = if ($Model -match 'qwen4-35b-a3b') { ' --gpu max' } else { '' }   # full offload fits with FA + q8_0 KV + parallel 1 (per-model json)
        $rc = Invoke-Lms "load $Model --identifier $ownId --ttl $Ttl --context-length $Context$gpu -y" 600
        if ($rc -ne 0 -and $Fallback -and $Fallback -ne $Model) {
            Write-Warning "lms load $Model failed ($rc); using $Fallback"
            $Model = $Fallback
            $rc = Invoke-Lms "load $Model --identifier $ownId --ttl $Ttl --context-length $([Math]::Min($Context, 32768)) -y" 600
        }
        $loaded = $true   # even a timed-out load may have left ours behind: the finally unloads this identifier, and only it
        if ($rc -ne 0) { throw "lms load $Model failed or timed out ($rc): $(Get-Content -Raw $lmsErr -ErrorAction SilentlyContinue)" }
    }

    for ($i = 0; $i -lt $PromptFile.Count; $i++) {
        $prompt = [IO.File]::ReadAllText($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PromptFile[$i]), [Text.Encoding]::UTF8)  # a plain string; Get-Content adds properties ConvertTo-Json serialises
        # $reqModel is the name asked of the server (an identifier); the model-specific fields follow the model key $Model.
        $body = New-ChatBody $reqModel $Model $System $prompt $useMax $useThink $useMethod
        $body = $body | ConvertTo-Json -Depth 6
        $t0 = Get-Date
        try {
            $r = Invoke-RestMethod "$api/chat/completions" -Method Post -ContentType "application/json; charset=utf-8" `
                -Body ([Text.Encoding]::UTF8.GetBytes($body)) -TimeoutSec $TimeoutSec
        } catch {
            Write-Host "local-llm: $($PromptFile[$i]) failed: $($_.Exception.Message) $($_.ErrorDetails.Message)"
            $failed = $true
            continue
        }
        $ans = Get-ChatAnswer $r
        $outPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutFile[$i])
        if ($ans.Why) {
            # No text: say why, write nothing (an empty draft must never look like an answer), keep the token row.
            Remove-Item -LiteralPath $outPath -ErrorAction SilentlyContinue
            $secs = [int]((Get-Date) - $t0).TotalSeconds
            if (-not (Test-Path $usage)) { "when,task,model,prompt_tokens,completion_tokens,seconds,prompt_file" | Out-File -Encoding utf8 $usage }
            "{0},{1},{2},{3},{4},{5},{6}" -f (Get-Date -Format s), $Task, $Model, $r.usage.prompt_tokens, $r.usage.completion_tokens, $secs, $PromptFile[$i] | Out-File -Append -Encoding utf8 $usage
            Write-Host "local-llm: $($PromptFile[$i]): $($ans.Why) (tokens: $(Format-ChatUsage (Get-ChatUsage $r)); cap $useMax, think=$useThink, $secs s)"
            if ($ans.Why -match 'thinking used the cap') { $capped = $true } else { $failed = $true }
            continue
        }
        $text = $ans.Text
        if ($ans.Truncated) { $text = $script:CutMarker + "`n" + $text; Write-Host "local-llm: $($PromptFile[$i]): cut at the token cap, marked in the draft" }
        $lim = Add-LineLimitMark $text $jobSet.MaxLines $jobSet.MaxLineChars   # #1957: over the job type's max_lines = marked, not cut, not re-run
        if ($lim.Over) { $text = $lim.Text; Write-Host "local-llm: $($PromptFile[$i]): over the line limit: $($lim.Why), marked in the draft" }
        [IO.File]::WriteAllText($outPath, $text, (New-Object Text.UTF8Encoding $false))
        $secs = [int]((Get-Date) - $t0).TotalSeconds
        if (-not (Test-Path $usage)) { "when,task,model,prompt_tokens,completion_tokens,seconds,prompt_file" | Out-File -Encoding utf8 $usage }
        "{0},{1},{2},{3},{4},{5},{6}" -f (Get-Date -Format s), $Task, $Model, $r.usage.prompt_tokens, $r.usage.completion_tokens, $secs, $PromptFile[$i] | Out-File -Append -Encoding utf8 $usage
        Write-Host "local-llm: $($OutFile[$i]) (tokens: $(Format-ChatUsage (Get-ChatUsage $r)); cap $useMax, think=$useThink, $secs s)"
    }
}
finally {
    if (-not $KeepLoaded) {
        # Only this run's own identifier is unloaded (never the model's name, never --all).
        if ($loaded) { Invoke-Lms "unload $ownId" 60 | Out-Null }
        # The server stops only if this run started it, the list shows nothing at all loaded and the hub's record
        # doesn't say it started the server for an app.
        if ($startedServer -and -not (Test-HubStartedServer)) {
            $left = Get-Loaded
            if ($null -ne $left -and $left.Count -eq 0) { Invoke-Lms "server stop" 60 | Out-Null }
        }
    }
    if ($gpuLock) { try { $gpuLock.Unlock(0, 1) } catch {}; $gpuLock.Dispose() }
    Remove-Item -LiteralPath $lmsOut, $lmsErr -ErrorAction SilentlyContinue   # after the unload and server stop above, which write them too
}
if ($failed) { exit 1 }
if ($capped) { exit 6 }   # #1957: thinking used the whole cap, no answer text
