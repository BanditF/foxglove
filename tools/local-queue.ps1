# MIT. The local-compute queue feeder (#1128). One batch per invocation, no loop, no timer:
# reads open issues labelled compute:local-llm, runs each through tools\local-llm.ps1 (the model
# wrapper) and posts ONE comment of at most 20 lines, marked "Local LLM draft (needs review): <model>",
# then adds the label local-review. Never closes an issue, never merges, never edits code.
# A Sonnet agent at low effort reviews every comment before it is used (docs/local-compute.md).
#
#   powershell -File tools\local-queue.ps1 -List        # print the queue and what would happen
#   powershell -File tools\local-queue.ps1 -DryRun      # same plan, plus the game state; nothing runs or posts
#   powershell -File tools\local-queue.ps1              # run one batch
#
# Issue body markers, one per line (docs/local-compute.md):
#   type: log-triage | pr-body-draft | release-notes | test-vectors | docs-prescreen
#   input: <path>     a RELATIVE path, looked up in the shared worktrees\_logs folder first, then the repo root (log-triage
#                     needs it). Refused: absolute paths, "..", links and anything that leaves those folders (#1958)
#   prompt: <text>    one line of extra instruction (the other types need input or prompt or both)
# Skipped: labelled local-review (already done) or needs-claude, and unknown or missing types. Every skipped issue is
# named with its reason in the summary (no type: marker / input: file not found / input: refused ... / not run) and in
# a comment-ready line, so none is skipped silently (#1959). Thinking per job type: tools\local-jobs.toml (#1957).
#
# Safety: exits 0 with "held: ..." if game-check says 3 OR Hideout's Gaming mode is on, at the start
# AND between jobs (the model takes VRAM). The Gaming mode check runs `hideout.exe --gaming`
# (contract 1.41: 3 = on, 0 = off, anything else = can't tell). Can't tell fails open, because
# game-check still runs; so does any error starting the exe. The exe is run only if its file name is
# hideout.exe and its bytes contain "--gaming": an older hideout.exe given that word would start
# Hideout or raise its window, so it is never run. A build that carries the word also carries the
# handler (crates/hideout/src/main.rs handles --gaming before any window or single-instance code).
# The union is never narrower than game-check alone. BelowNormal priority. Hard caps: -JobTimeoutSec per job, -BatchTimeoutSec
# for the batch, -MaxJobs jobs. On a timeout the wrapper's process tree is killed by its exact PID
# and the model is unloaded with lms.exe by exact path (and the server stopped if this run found it
# down), so nothing stays resident. The wrapper appends the tools\local-llm-usage.csv row per job
# (task = local-queue:<type>). Helpers come from scripts\ops (ops-common.ps1, game-check.ps1);
# -OpsScripts points elsewhere if this file is copied out of the repo.
#
# Sharing the model (SD5): the queue is a guest on the PC's one model server. Per job it (1) takes the
# same GPU lock the Workbench takes (arete-gpu.lock, byte 0, one try, no wait: held = the batch holds),
# for the whole job; (2) reads what is loaded (`lms ps --json`) and HOLDS while a `hideout-workbench-*`
# instance or one the Workbench's record (`local-loads.json`) lists is loaded; (3) gives the wrapper its
# own identifier (`local-queue-<pid>-<n>`, env FOXGLOVE_LLM_IDENTIFIER) and tells it the lock is held
# (FOXGLOVE_GPU_LOCK_HELD); a model someone else loaded is "someone else's": used as is when it is the
# queue's model (FOXGLOVE_LLM_USE_LOADED) and never unloaded, reloaded or counted as the queue's own;
# (4) unloads only its own identifier (never by model name, never `--all`), after a kill, after gaming
# and after each job, and stops the server only when it found it down, nothing at all is loaded and the
# hub's record (`local-services.json`) doesn't say the hub started it for an app. A wrapper that doesn't
# carry FOXGLOVE_LLM_IDENTIFIER yet is not trusted near anyone else's model: the batch holds while one is
# loaded (docs/local-compute.md has the patch for the git-ignored wrapper).
[CmdletBinding()]
param(
    [switch]$List,
    [Alias('WhatIf')][switch]$DryRun,
    [string]$Repo = 'BanditF/foxglove',
    [int]$JobTimeoutSec = 600,
    [int]$BatchTimeoutSec = 2700,
    [int]$MaxJobs = 5,
    [string]$Model,                                     # default: the first Qwen of the Workbench's models.toml (tools\local-common.ps1)
    [string]$LlmScript,                                 # default: env FOXGLOVE_LOCAL_LLM, else tools\local-llm.ps1 next to this script
    [string]$OpsScripts,                                # default: ..\scripts\ops next to this script (computed below: $PSScriptRoot is empty in a param default under -File)
    [string]$Gh = 'gh',
    [string]$Lms,                                       # default: env FOXGLOVE_LMS, else lm-studio.toml's lms (tools\local-common.ps1)
    [string[]]$AllowRoot = @(),                         # extra folders a relative input: path is looked up in (after _logs and the repo)
    [string]$LogsDir,                                   # the shared _logs folder; default: the first worktrees\_logs or wt\_logs found walking up from this checkout
    [string]$GpuLock,                                   # default: env FOXGLOVE_GPU_LOCK, else the route file's gpu_lock (tools\local-common.ps1)
    [string]$WorkbenchRecord,                           # default: the Workbench's <data>\local-loads.json
    [string]$HubRecord,                                 # default: the hub's local-services.json
    [string]$ServerServiceId = 'lm-studio',             # the hub's id for the model server (module.toml [[local_service]])
    [int]$HubTimeoutSec = 3,                            # how long hideout.exe --gaming may take (tests shorten it)
    [string]$HideoutExe                                 # test override only (honoured under FOXGLOVE_TEST_MODE); default: the installed app
)
$ErrorActionPreference = 'Stop'
# Defaults that need $PSScriptRoot are computed here, not in param defaults (it is empty there under `powershell -File`).
if (-not $OpsScripts) { $OpsScripts = Join-Path $PSScriptRoot '..\scripts\ops' }
$localCommon = Join-Path $PSScriptRoot 'local-common.ps1'
if (Test-Path -LiteralPath $localCommon) { . $localCommon }
if (-not $Model) { $Model = if (Get-Command Get-LocalDefaultModel -ErrorAction SilentlyContinue) { (Get-LocalDefaultModel).Model } else { throw 'tools\local-common.ps1 is missing: the default model comes from it' } }
if (-not $Lms) { $Lms = if (Get-Command Get-LmStudioRuntime -ErrorAction SilentlyContinue) { (Get-LmStudioRuntime).Lms } else { Join-Path $env:USERPROFILE '.lmstudio\bin\lms.exe' } }
if (-not $GpuLock) { $GpuLock = if ($env:FOXGLOVE_GPU_LOCK) { $env:FOXGLOVE_GPU_LOCK } elseif (Get-Command Get-LmStudioRuntime -ErrorAction SilentlyContinue) { (Get-LmStudioRuntime).GpuLock } else { $null } }
# The hub exe: the installed app. -HideoutExe / env FOXGLOVE_HIDEOUT_EXE (and LQ_ALLOW_ANY_HIDEOUT_EXE below) are test overrides: default-deny,
# honoured only under FOXGLOVE_TEST_MODE (any non-empty value, as scripts\ops\test-guard.ps1); otherwise ignored with one line. A path must be rooted.
function Resolve-HubExe([string]$Explicit) {
    $installed = if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'Programs\Hideout\hideout.exe' } else { $null }
    $want = if ($Explicit) { $Explicit } else { $env:FOXGLOVE_HIDEOUT_EXE }
    if (-not $want) { return $installed }
    if ([string]::IsNullOrEmpty($env:FOXGLOVE_TEST_MODE)) { Write-Host 'local-queue: ignoring the hideout.exe override (it is honoured only under FOXGLOVE_TEST_MODE)'; return $installed }
    if (-not [IO.Path]::IsPathRooted($want)) { Write-Host 'local-queue: ignoring the hideout.exe override (it must be a full path)'; return $installed }
    $want
}
$HideoutExe = Resolve-HubExe $HideoutExe
$script:Types = 'log-triage', 'pr-body-draft', 'release-notes', 'test-vectors', 'docs-prescreen'
$script:Instruction = @{
    'log-triage'     = 'Summarise the failures in the log below and their most likely causes, quoting the log line that shows each. List only failures that are in the log. If there are none, say so in one line.'
    'pr-body-draft'  = 'Draft a pull request description (what changed and why, what was tested) from the material below. Use only the material.'
    'release-notes'  = 'Draft short user-facing release notes (bullets) from the material below. Use only the material.'
    'test-vectors'   = 'Draft test vectors (input and expected output, one per line) from the spec below. Use only the spec; mark any gap in it as GAP.'
    'docs-prescreen' = 'Review the documentation text below for contradictions, stale statements and broken references. List concrete findings with the quoted text; no style comments.'
}

function Get-Marker([string]$Body, [string]$Key) {
    $m = [regex]::Match($Body, "(?im)^[ \t>*-]*$Key[ \t]*:[ \t]*(.+?)[ \t]*$")
    if ($m.Success) { $m.Groups[1].Value.Trim().Trim('`', '"', "'") } else { $null }
}

# Pure: the parsed job description of one issue.
function Get-JobSpec($Issue) {
    $body = [string]$Issue.body
    [pscustomobject]@{
        Number = [int]$Issue.number; Title = [string]$Issue.title
        Labels = @($Issue.labels | ForEach-Object { $_.name })
        Type = $(if ($t = Get-Marker $body 'type') { $t.ToLowerInvariant() }); Input = (Get-Marker $body 'input'); Prompt = (Get-Marker $body 'prompt')
    }
}

# Pure: $null if the job can run, else the reason it is skipped.
function Get-SkipReason($Spec) {
    if ($Spec.Labels -contains 'local-review') { return 'already has local-review' }
    if ($Spec.Labels -contains 'needs-claude') { return 'labelled needs-claude' }
    if (-not $Spec.Type) { return 'no type: marker' }
    if ($script:Types -notcontains $Spec.Type) { return "unknown type '$(ConvertTo-SafeText $Spec.Type 40 -Inline)'" }   # untrusted text: defused before it reaches a summary or comment line
    if ($Spec.Type -eq 'log-triage' -and -not $Spec.Input) { return 'log-triage needs input:' }
    if (-not $Spec.Input -and -not $Spec.Prompt) { return 'needs input: or prompt:' }
    $null
}

# Pure-ish (reads the disk for folders only): the shared _logs folder for a checkout at $RepoRoot. Walks up from the
# checkout, nearest first; at each folder it takes the first of: the folder itself (when it is named `worktrees` or `wt`),
# its `worktrees` child, its `wt` child, that has a `_logs` folder (a worktrees\<name> layout, a wt\<name> layout, and the
# main checkout beside either). None exists: where it would be (the parent's _logs when the parent is named `worktrees` or
# `wt`, else the parent's worktrees\_logs).
function Get-DefaultLogsDir([string]$RepoRoot) {
    $repo = [IO.Path]::GetFullPath($RepoRoot).TrimEnd('\')
    $names = @('worktrees', 'wt')
    $a = Split-Path -Parent $repo
    $fallback = if ($a -and ($names -contains (Split-Path -Leaf $a))) { Join-Path $a '_logs' } elseif ($a) { Join-Path $a 'worktrees\_logs' } else { $null }
    while ($a) {
        $cands = @()
        if ($names -contains (Split-Path -Leaf $a)) { $cands += Join-Path $a '_logs' }
        foreach ($n in $names) { $cands += Join-Path $a "$n\_logs" }
        foreach ($c in $cands) { if (Test-Path -LiteralPath $c -PathType Container) { return $c } }
        $a = Split-Path -Parent $a
    }
    $fallback
}

# The folders an input: path is looked up in, in order: the shared _logs, the repo root, then -AllowRoot extras.
function Get-InputRoots([string[]]$Extra) {
    $repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
    $logs = if ($LogsDir) { $LogsDir } else { Get-DefaultLogsDir $repo }
    @(@($logs, $repo) + @($Extra) | Where-Object { $_ } | ForEach-Object { [IO.Path]::GetFullPath($_).TrimEnd('\') })
}

# True if any existing part of $Full below $Root is a link (symlink or junction).
function Test-LinkBelow([string]$Root, [string]$Full) {
    $cur = $Root
    foreach ($seg in $Full.Substring($Root.Length).Trim('\').Split('\')) {
        if (-not $seg) { continue }
        $cur = Join-Path $cur $seg
        $it = Get-Item -LiteralPath $cur -Force -ErrorAction SilentlyContinue
        if ($it -and ($it.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return $true }
    }
    $false
}

# The input: file for a marker. @{ Path; Why }: Path when found, else Why in plain words. Refused (never looked up): empty,
# one leading `_logs/` dropped first; absolute (a drive, a UNC or a leading slash), a colon anywhere, "..", a link on the way. Looked up: each root in order, the
# first that has the file; a path that resolves outside its root is refused.
function Resolve-JobInput([string]$Path, [string[]]$Roots) {
    # An issue body may say `_logs/x.log` for the shared folder's own x.log: one leading `_logs/` or `_logs\` is dropped, nothing else.
    if ($Path) { $Path = [regex]::Replace($Path, '^_logs[\\/]', '') }
    if (-not $Path -or $Path.IndexOfAny([IO.Path]::GetInvalidPathChars()) -ge 0) { return @{ Path = $null; Why = 'input: refused (not a usable path)' } }
    if ([IO.Path]::IsPathRooted($Path) -or $Path.StartsWith('/') -or $Path.StartsWith('\')) { return @{ Path = $null; Why = 'input: refused (absolute path; use a path relative to _logs or the repo)' } }
    if ($Path.Contains(':')) { return @{ Path = $null; Why = 'input: refused (":" in the path)' } }
    if (@($Path -split '[\\/]' | Where-Object { $_ -eq '..' }).Count) { return @{ Path = $null; Why = 'input: refused (".." leaves the allowed folders)' } }
    # Per segment (any root): no dot-names (.git, .claude, .env), no `target`, no 8.3 aliases (~1), no trailing dot or space
    # (Windows drops them, so `x .` is `x`), no device names (CON, NUL.txt, COM1.log, CONIN$ ...). Plain files and folders only.
    $device = '^(?i:CON|PRN|AUX|NUL|COM[0-9\u00B9\u00B2\u00B3]|LPT[0-9\u00B9\u00B2\u00B3]|CONIN\$|CONOUT\$)$'
    foreach ($seg in @($Path -split '[\\/]' | Where-Object { $_ -and $_ -ne '.' })) {
        if ($seg.StartsWith('.')) { return @{ Path = $null; Why = 'input: refused (a dot-name such as .git or .env)' } }
        if ($seg -ieq 'target') { return @{ Path = $null; Why = 'input: refused (build output folder)' } }
        if ($seg -match '~\d') { return @{ Path = $null; Why = 'input: refused (a short 8.3 name)' } }
        if ($seg.EndsWith(' ') -or $seg.EndsWith('.')) { return @{ Path = $null; Why = 'input: refused (name ends in a dot or space)' } }
        if ((($seg -split '\.')[0]).TrimEnd() -match $device) { return @{ Path = $null; Why = 'input: refused (a device name)' } }
    }
    foreach ($r in $Roots) {
        try { $full = [IO.Path]::GetFullPath((Join-Path $r $Path)) } catch { continue }
        $root = $r.TrimEnd('\')
        if (-not $full.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase)) { return @{ Path = $null; Why = 'input: refused (leaves the allowed folders)' } }
        if (-not (Test-Path -LiteralPath $full -PathType Leaf)) { continue }
        if (Test-LinkBelow $root $full) { return @{ Path = $null; Why = 'input: refused (a link on the way)' } }
        return @{ Path = $full; Why = $null }
    }
    @{ Path = $null; Why = 'input: file not found (looked in _logs, then the repo)' }
}

# Why an issue is skipped, or $null: the spec's own reasons, then its input. @{ Why; In }.
function Get-JobPlan($Spec, [string[]]$Roots) {
    $why = Get-SkipReason $Spec
    $in = $null
    if (-not $why -and $Spec.Input) {
        $r = Resolve-JobInput $Spec.Input $Roots
        if ($r.Why) { $why = $r.Why } else { $in = $r.Path }
    }
    @{ Why = $why; In = $in }
}

# Pure: the prompt text. $Material is already read (tail for logs, head otherwise).
function New-JobPrompt($Spec, [string]$Material) {
    $p = New-Object System.Collections.Generic.List[string]
    $p.Add($script:Instruction[$Spec.Type])
    $max = 18; $chars = 160
    if (Get-Command Get-LocalJobSettings -ErrorAction SilentlyContinue) { $js = Get-LocalJobSettings "local-queue:$($Spec.Type)"; if ($js.MaxLines -ge 1) { $max = $js.MaxLines }; if ($js.MaxLineChars -ge 1) { $chars = $js.MaxLineChars } }
    $p.Add("Answer in at most $max lines, each at most $chars characters, one finding per line, no sub-bullets. Plain text, no preamble. Copy code, regexes and paths exactly; never replace [ ] with ( ). Invent nothing that is not in the input.")
    if ($Spec.Prompt) { $p.Add("Extra instruction from the issue: $($Spec.Prompt)") }
    if ($Material) { $p.Add("--- INPUT ---`n$Material`n--- END INPUT ---") }
    $p -join "`n`n"
}

# Pure: the comment, never more than 20 lines (header + at most 19).
function Format-Comment([string]$Text, [string]$ModelName) {
    $lines = New-Object System.Collections.Generic.List[string]
    $prevBlank = $true
    foreach ($l in ($Text -split "`r?`n")) {
        $t = (ConvertTo-SafeText $l).TrimEnd()   # model output quotes untrusted text: no @mention, #N, link or [ ] survives as live markup
        if (-not $t) { if ($prevBlank) { continue }; $prevBlank = $true } else { $prevBlank = $false }
        $lines.Add($t)
    }
    while ($lines.Count -and -not $lines[$lines.Count - 1]) { $lines.RemoveAt($lines.Count - 1) }
    $body = @($lines | Select-Object -First 19)
    "Local LLM draft (needs review): $ModelName`n" + ($body -join "`n")
}

function Read-Material([string]$Path, [string]$Type) {
    $raw = [IO.File]::ReadAllText($Path, [Text.Encoding]::UTF8)
    $max = 24000   # about 6k tokens, well inside the wrapper's 16k context
    if ($raw.Length -le $max) { return $raw }
    if ($Type -eq 'log-triage') { return "(start of log cut)`n" + $raw.Substring($raw.Length - $max) }
    $raw.Substring(0, $max) + "`n(rest cut)"
}

# Runs a command with a hard wait; on timeout kills the whole tree by exact PID. @{Code; Out; Err}; Code -1 = killed.
# The token counts the wrapper printed ("tokens: prompt=P completion=C reasoning=R", numbers or n/a, from the reply's usage field),
# as a summary note for issue $Num, or $null. Only digits and n/a are ever taken from the text.
function Get-TokenNote([string]$Out, [int]$Num) {
    $m = [regex]::Match([string]$Out, '(?m)tokens: prompt=(\d{1,12}|n/a) completion=(\d{1,12}|n/a) reasoning=(\d{1,12}|n/a)')
    if (-not $m.Success) { return $null }
    "#$Num tokens prompt=$($m.Groups[1].Value) completion=$($m.Groups[2].Value) reasoning=$($m.Groups[3].Value)"
}

function Invoke-Hard([string]$File, [string[]]$Arguments, [int]$TimeoutSec) {
    # Scratch files live under the ops folder (never %TEMP%); tests point FOXGLOVE_OPS_DIR at a folder under the worktree.
    $sd = if (Get-Command Get-OpsDir -ErrorAction SilentlyContinue) { Join-Path (Get-OpsDir) 'local-queue\tmp' } else { Join-Path $PSScriptRoot '..\target\lq-tmp' }
    New-Item -ItemType Directory -Force $sd | Out-Null
    $o = Join-Path $sd ([guid]::NewGuid().ToString('N') + '.out'); $e = Join-Path $sd ([guid]::NewGuid().ToString('N') + '.err')
    try {
        $argLine = ($Arguments | ForEach-Object { if ($_ -match '[\s"]' -or $_ -eq '') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }) -join ' '
        $sp = @{ FilePath = $File; NoNewWindow = $true; PassThru = $true; RedirectStandardOutput = $o; RedirectStandardError = $e }
        if ($argLine) { $sp.ArgumentList = $argLine }
        $p = Start-Process @sp
        $null = $p.Handle
        if (-not $p.WaitForExit([Math]::Max(1, $TimeoutSec) * 1000)) {
            & taskkill.exe /T /F /PID $p.Id 2>&1 | Out-Null
            $left = if ($p.WaitForExit(3000)) { 'timeout' } else { 'timeout (left running)' }
            return @{ Code = -1; Out = ''; Err = $left }
        }
        $p.WaitForExit()
        @{ Code = $p.ExitCode; Out = [IO.File]::ReadAllText($o); Err = [IO.File]::ReadAllText($e) }
    } finally { Remove-Item $o, $e -ErrorAction SilentlyContinue }
}

function Test-ServerUp {
    # Tests pin it (the real port may be up: a pilot's TTL leaves it); "0,1" = down on the first read, up on every later one.
    if ($env:LQ_SERVER_UP) {
        $seq = @($env:LQ_SERVER_UP -split ',')
        $script:UpReads = 1 + [int]$script:UpReads
        return $seq[[Math]::Min($script:UpReads, $seq.Count) - 1] -eq '1'
    }
    try { Invoke-RestMethod 'http://127.0.0.1:1234/v1/models' -TimeoutSec 2 | Out-Null; $true } catch { $false }
}

# --- sharing the model server (SD5) ---

# The hub's folder, found as the hub finds it (HIDEOUT_CONFIG_DIR, HIDEOUT_HOME, else %LOCALAPPDATA%\Hideout).
function Get-HubHome($Env = $null) {
    $e = { param($k) if ($Env) { $Env[$k] } else { [Environment]::GetEnvironmentVariable($k) } }
    if (& $e 'HIDEOUT_CONFIG_DIR') { return (& $e 'HIDEOUT_CONFIG_DIR') }
    if (& $e 'HIDEOUT_HOME') { return (& $e 'HIDEOUT_HOME') }
    Join-Path (& $e 'LOCALAPPDATA') 'Hideout'
}
# (F6 S5) The Workbench's data folder as the Workbench itself resolves it (store::live_data_dir_from), read only: nothing
# here writes any folder. In order: the test/lab FOXGLOVE_CONFIG_DIR\workbench; the HIDEOUT_DATA_ROOT the hub handed, when it
# passes the SDK's check (absolute, no "..", no short 8.3 name, a drive path, not a link) and holds migrated.json; the lab hub's
# lab-app-data\hideout.workbench (HIDEOUT_CONFIG_DIR set) and the hub's app-data\hideout.workbench, each when it holds
# migrated.json; else the old <hub>\workbench. A root with migrating.partial and no marker is an unfinished copy: the Workbench
# keeps the old folder then (read-only), so the old folder is returned and the unfinished root is never read. A handed root
# without the marker is not trusted. The marker and the sentinel must be files (a folder of that name is neither).
function Test-DataRootOk([string]$Path) {
    if (-not $Path -or -not [IO.Path]::IsPathRooted($Path)) { return $false }
    if ($Path -match '^[\\/]{2}' -or $Path -notmatch '^[A-Za-z]:[\\/]') { return $false }   # network/device prefix, or no drive
    foreach ($seg in ($Path -split '[\\/]')) { if ($seg -eq '..' -or $seg.Contains('~')) { return $false } }
    try { $i = Get-Item -LiteralPath $Path -Force -ErrorAction Stop; if ($i.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false } } catch {}
    $true
}
function Get-WorkbenchDataDir($Env = $null) {
    $e = { param($k) if ($Env) { $Env[$k] } else { [Environment]::GetEnvironmentVariable($k) } }
    $fox = & $e 'FOXGLOVE_CONFIG_DIR'
    if ($fox) { return (Join-Path $fox 'workbench') }
    $hub = if ($Env) { Get-HubHome $Env } else { Get-HubHome }
    $old = Join-Path $hub 'workbench'
    $marked = { param($r) Test-Path -LiteralPath (Join-Path $r 'migrated.json') -PathType Leaf }
    $unfinished = { param($r) (Test-Path -LiteralPath (Join-Path $r 'migrating.partial') -PathType Leaf) -and -not (& $marked $r) }
    $roots = New-Object System.Collections.Generic.List[string]
    $handed = & $e 'HIDEOUT_DATA_ROOT'
    if ($handed -and (Test-DataRootOk $handed)) { $roots.Add($handed) }
    # A lab hub (HIDEOUT_CONFIG_DIR) keeps its modules' roots in lab-app-data.
    if (& $e 'HIDEOUT_CONFIG_DIR') { $roots.Add((Join-Path (Join-Path $hub 'lab-app-data') 'hideout.workbench')) }
    $roots.Add((Join-Path (Join-Path $hub 'app-data') 'hideout.workbench'))
    foreach ($root in $roots) {
        if (& $unfinished $root) { return $old }
        if (& $marked $root) { return $root }
    }
    $old
}
function Get-WorkbenchRecordPath {
    if ($WorkbenchRecord) { return $WorkbenchRecord }
    Join-Path (Get-WorkbenchDataDir) 'local-loads.json'
}
function Get-HubRecordPath { if ($HubRecord) { $HubRecord } else { Join-Path (Get-HubHome) 'local-services.json' } }

# The GPU lock, the way the Workbench takes it (an exclusive lock on byte 0 of the file, holder words beside it
# in <file>.holder). ONE try, no wait, no loop: held by someone else = @{ Fs = $null; Why }. Dropped by the OS if
# this process dies.
function Enter-GpuLock([string]$Path, [string]$Purpose) {
    try {
        $dir = Split-Path -Parent $Path
        if ($dir) { New-Item -ItemType Directory -Force $dir | Out-Null }
        $fs = New-Object IO.FileStream($Path, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::ReadWrite)
    } catch { return @{ Fs = $null; Why = "couldn't open the GPU lock file ($($_.Exception.Message))" } }
    try {
        if ($fs.Length -eq 0) { $fs.WriteByte(0); $fs.Flush() }
        $fs.Lock(0, 1)
    } catch {
        $fs.Dispose()
        $who = ''
        try { $h = Get-Content -Raw -LiteralPath ($Path + '.holder') | ConvertFrom-Json; if ($h.purpose) { $who = " ($($h.purpose))" } } catch {}
        return @{ Fs = $null; Why = "another job has the GPU$who" }
    }
    try {
        $info = @{ pid = $PID; purpose = $Purpose; since = (Get-Date -Format 'yyyy-MM-ddTHH:mm:ss') } | ConvertTo-Json -Compress
        [IO.File]::WriteAllText($Path + '.holder', $info, (New-Object Text.UTF8Encoding $false))
    } catch {}   # words only
    @{ Fs = $fs; Why = $null }
}
function Exit-GpuLock($Lock) {
    if (-not $Lock -or -not $Lock.Fs) { return }
    try { $Lock.Fs.Unlock(0, 1) } catch {}
    $Lock.Fs.Dispose()
}

# What the server lists as loaded, through `lms ps --json`: @{ Ok; Answered; Items = @(@{ Id; Key }) }. The tool's own
# answer is the evidence: a clean list (even `[]`) is Ok and Answered. The 2 s HTTP probe is never evidence of "nothing
# loaded" (a busy server misses it): it only explains a tool that fails. Tool fails and the probe says up = no reading
# (Ok = $false, the batch holds); tool fails and the probe says down = the server is down, nothing is loaded (Ok, not
# Answered). An entry with no usable id (a renamed field) makes the whole list unreadable, never a shorter one.
function Get-Loaded {
    $none = @{ Ok = $false; Answered = $false; Items = @() }
    if (-not (Test-Path -LiteralPath $Lms)) { return $none }
    $r = Invoke-Hard $Lms @('ps', '--json') 30
    if ($r.Code -ne 0 -or $r.Out.Trim() -notmatch '^\[') {
        if ($r.Code -ne -1 -and -not (Test-ServerUp)) { return @{ Ok = $true; Answered = $false; Items = @() } }
        return $none
    }
    try { $parsed = ConvertFrom-Json $r.Out } catch { return $none }
    $n = 0
    $items = @(foreach ($e in $parsed) {
        $n++
        $key = [string]$e.modelKey
        $id = if ($e.identifier) { [string]$e.identifier } else { $key }
        if ($id) { @{ Id = $id; Key = $key } }
    })
    if ($items.Count -ne $n) { return $none }
    @{ Ok = $true; Answered = $true; Items = $items }
}

# The identifiers the Workbench's record lists (<data>\local-loads.json). A missing file lists none; a file that
# can't be read or understood is Ok = $false.
function Read-WorkbenchIds([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return @{ Ok = $true; Ids = @() } }
    try {
        $j = Get-Content -Raw -LiteralPath $Path | ConvertFrom-Json
        if ($null -eq $j -or $j.PSObject.Properties.Name -notcontains 'loads') { return @{ Ok = $false; Ids = @() } }
        @{ Ok = $true; Ids = @(foreach ($l in @($j.loads)) { if ($l.identifier) { [string]$l.identifier } }) }
    } catch { @{ Ok = $false; Ids = @() } }
}

# True when the hub's record says it started the model server for an app (or the record can't be read: no proof it
# isn't). The hub's own stop is the only thing that ends such a server.
function Test-HubStartedServer([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $false }
    try {
        $j = Get-Content -Raw -LiteralPath $Path | ConvertFrom-Json
        foreach ($l in @($j.started)) { if ($l.service -eq $ServerServiceId) { return $true } }
        $false
    } catch { $true }
}

# Pure: whose is a loaded model? 'own' (this run's identifier), 'workbench' (hideout-workbench-* or listed in the
# Workbench's record), else 'foreign' (someone else's: another app, the user's, a dead queue run).
function Get-LoadOwner($Entry, [string]$OwnPrefix, [string[]]$WorkbenchIds) {
    $id = [string]$Entry.Id
    if ($id.StartsWith($OwnPrefix, [StringComparison]::OrdinalIgnoreCase)) { return 'own' }
    if ($id.StartsWith('hideout-workbench-', [StringComparison]::OrdinalIgnoreCase)) { return 'workbench' }
    if (@($WorkbenchIds | Where-Object { $_ -ieq $id }).Count) { return 'workbench' }
    'foreign'
}

# Pure: may a job start with this on the server? @{ Hold = $null or the plain-words reason; UseLoaded = $null or the
# identifier of someone else's load of the queue's own model, to use as it is }.
function Get-JobGate($Loaded, $Record, [string]$ModelName, [bool]$WrapperOk, [string]$OwnPrefix) {
    if (-not $Loaded.Ok) { return @{ Hold = "Paused: couldn't tell what is loaded in the model server. Run this again later."; UseLoaded = $null } }
    $mine = @($Loaded.Items | Where-Object { (Get-LoadOwner $_ $OwnPrefix $Record.Ids) -eq 'workbench' })
    if ($mine.Count) { return @{ Hold = 'Paused: the Workbench is using the local model. Run this again when it is done.'; UseLoaded = $null } }
    $foreign = @($Loaded.Items | Where-Object { (Get-LoadOwner $_ $OwnPrefix $Record.Ids) -eq 'foreign' })
    if (-not $foreign.Count) { return @{ Hold = $null; UseLoaded = $null } }
    if (-not $Record.Ok) { return @{ Hold = "Paused: couldn't read the Workbench's record of its models, and another model is loaded. Run this again later."; UseLoaded = $null } }
    if (-not $WrapperOk) { return @{ Hold = 'Paused: a model someone else loaded is in use and tools\local-llm.ps1 is not updated to leave it alone (docs/local-compute.md, SD5). Run this again when it is unloaded.'; UseLoaded = $null } }
    $same = @($foreign | Where-Object { $_.Key -ieq $ModelName -or $_.Id -ieq $ModelName -or ([string]$_.Key).EndsWith("/$ModelName", [StringComparison]::OrdinalIgnoreCase) }) | Select-Object -First 1
    @{ Hold = $null; UseLoaded = $(if ($same) { $same.Id } else { $null }) }
}

# The wrapper carries the identifier rule when its text reads the variable and loads with --identifier (read only,
# never run; both strings must be there, so a mention in a comment alone is not enough).
function Test-WrapperOwnsIdentifier([string]$Path) {
    try { $t = [IO.File]::ReadAllText($Path); $t.Contains('$env:FOXGLOVE_LLM_IDENTIFIER') -and $t.Contains('--identifier') } catch { $false }
}

# Unloads this run's own identifier, and only that (never by the model's name, never everything). Blind = the
# wrapper was killed or told to stop, so its own unload may not have run: ask regardless of the list.
function Remove-OwnLoad([string]$OwnId, [bool]$Blind) {
    if (-not (Test-Path -LiteralPath $Lms)) { return }
    if (-not $Blind) {
        $l = Get-Loaded
        if ($l.Ok -and -not @($l.Items | Where-Object { $_.Id -ieq $OwnId }).Count) { return }
    }
    $null = Invoke-Hard $Lms @('unload', $OwnId) 60
}

# Stops the server only when this run found it down, the list shows nothing at all loaded and the hub's record
# doesn't say it started the server for an app. Called with the GPU lock held.
function Stop-ServerIfOurs([bool]$ServerWasUp) {
    if ($ServerWasUp -or -not (Test-Path -LiteralPath $Lms)) { return }
    if (Test-HubStartedServer (Get-HubRecordPath)) { return }
    $l = Get-Loaded
    if (-not $l.Ok -or $l.Items.Count) { return }
    $null = Invoke-Hard $Lms @('server', 'stop') 60
}

# game-check.ps1 says compute is held (exit 3). Returns $null when it is free, else the reason line it printed
# (`held: game running (...)` or `busy: GPU 62%`, #1994), or a plain `held` when it printed none.
function Test-GameRunning {
    $gc = Join-Path $OpsScripts 'game-check.ps1'
    $r = Invoke-Hard (Get-Command powershell).Source @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $gc, '-Quiet', '-Reason') 60
    if ($r.Code -ne 3) { return $null }
    $line = @(([string]$r.Out) -split "`r?`n" | Where-Object { $_ -match '^(held|busy): ' }) | Select-Object -First 1
    if ($line) { $line } else { 'held: game running' }
}

# The plain-words hold for a `busy: ...` / `held: ...` line (the queue's summary and the issue comments read it).
function Get-HoldWords([string]$Line) {
    if ($Line -match '(?m)\bbusy: ([^\r\n]+?)\s*$') { "the PC is busy ($($Matches[1])), no game. Run this again when the load drops." }
    else { 'game running. Close the game, then run this again.' }
}

# True only if the file's bytes contain "--gaming" (the word a 1.41+ hideout.exe carries). Read-only; never runs the exe.
function Test-ExeKnowsGaming([string]$Path) {
    if (-not $Path -or -not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $false }
    $needle = [Text.Encoding]::ASCII.GetBytes('--gaming')
    $buf = New-Object byte[] 1048576
    $keep = $needle.Length - 1
    try { $fs = [IO.File]::Open($Path, 'Open', 'Read', 'ReadWrite') } catch { return $false }
    try {
        $have = 0
        while (($n = $fs.Read($buf, $have, $buf.Length - $have)) -gt 0) {
            $total = $have + $n
            if ([Text.Encoding]::GetEncoding(28591).GetString($buf, 0, $total).Contains('--gaming')) { return $true }
            $have = [Math]::Min($keep, $total)
            [Array]::Copy($buf, $total - $have, $buf, 0, $have)
        }
    } finally { $fs.Dispose() }
    $false
}

# The hub's gaming fact through `hideout.exe --gaming`: 'on', 'off' or 'unknown' (+ Note, in plain words for the
# summary line; codes and paths go to -Verbose only). Only 0 is off and only 3 is on; every other code (5 no app
# running, 2 older hub, 4 busy, 1 foreign or unreadable, 6 Hideout is still checking for games or can't check, killed on the time limit) and any error starting the exe
# is unknown.
function Get-HubGaming {
    $leaf = Split-Path -Leaf ([string]$HideoutExe)
    # Outside tests the file must be named hideout.exe (a stub in a test says so with LQ_ALLOW_ANY_HIDEOUT_EXE).
    $anyName = ($env:LQ_ALLOW_ANY_HIDEOUT_EXE -eq '1' -and -not [string]::IsNullOrEmpty($env:FOXGLOVE_TEST_MODE))
    if (-not $HideoutExe -or -not [IO.Path]::IsPathRooted([string]$HideoutExe) -or ($leaf -ne 'hideout.exe' -and -not $anyName) -or -not (Test-ExeKnowsGaming $HideoutExe)) {
        Write-Verbose "gaming check skipped: no usable hideout.exe with --gaming at $HideoutExe"
        return @{ State = 'unknown'; Note = "Couldn't check whether the app's Gaming mode is on (the app isn't installed here, or is too old to say). Only the game check ran. Update the app to turn this check on." }
    }
    try { $r = Invoke-Hard $HideoutExe @('--gaming') $HubTimeoutSec }
    catch {
        Write-Verbose "gaming check could not start $HideoutExe : $_"
        return @{ State = 'unknown'; Note = "Couldn't ask the app about Gaming mode. Only the game check ran. Reinstall the app if this keeps happening." }
    }
    switch ($r.Code) {
        3 { @{ State = 'on'; Note = $null } }
        0 { @{ State = 'off'; Note = $null } }
        6 {
            Write-Verbose 'gaming check: the app says unknown (exit 6): still checking for games, or can''t'
            @{ State = 'unknown'; Note = "The app can't say yet whether a game is running (it is still checking, or can't check). Only the game check ran." }
        }
        default {
            Write-Verbose "gaming check could not tell (code $($r.Code), $($r.Err))"
            $why = if ($r.Code -eq -1) { "The app didn't answer in $HubTimeoutSec s." } else { "The app isn't running or didn't answer." }
            @{ State = 'unknown'; Note = "Couldn't ask the app about Gaming mode. $why Only the game check ran. Start the app to have Gaming mode respected." }
        }
    }
}

$script:HubNoted = $false
# $null if nothing says gaming, else the plain-words reason(s). Either source holds; unknown hub = game-check alone.
function Get-GamingHold([hashtable]$Res) {
    $why = New-Object System.Collections.Generic.List[string]
    $gl = Test-GameRunning
    if ($gl) { $why.Add((Get-HoldWords $gl)) }
    $h = Get-HubGaming
    if ($h.State -eq 'on') { $why.Add("Paused while you're gaming. Turn off Gaming mode in the tray menu to continue.") }
    elseif ($h.Note -and -not $script:HubNoted) {
        $script:HubNoted = $true
        if ($Res) { $Res.Notes += $h.Note } else { Write-Host $h.Note }
    }
    if ($why.Count) { $why -join ' ' } else { $null }
}

function Get-Queue {
    $r = Invoke-Hard $Gh @('issue', 'list', '-R', $Repo, '-l', 'compute:local-llm', '--state', 'open', '--json', 'number,title,body,labels') 60
    if ($r.Code -ne 0) { throw "gh issue list failed ($($r.Code)): $($r.Err)" }
    if (-not $r.Out.Trim()) { return @() }
    $parsed = ConvertFrom-Json $r.Out   # 5.1 emits a JSON array as one object: enumerate with foreach
    @(foreach ($i in $parsed) { Get-JobSpec $i }) | Sort-Object Number
}

function Show-Plan($Queue) {
    if (-not $Queue.Count) { Write-Host 'queue empty (no open compute:local-llm issues)'; return }
    $n = 0
    foreach ($s in $Queue) {
        $why = (Get-JobPlan $s (Get-InputRoots $AllowRoot)).Why
        if (-not $why) { $n++; if ($n -gt $MaxJobs) { $why = "over -MaxJobs $MaxJobs" } }
        $state = if ($why) { "skip ($why)" } else { 'would run' }
        Write-Host ("#{0} [{1}] {2}: {3}" -f $s.Number, $(if ($s.Type) { ConvertTo-SafeText $s.Type 40 -Inline } else { '-' }), (ConvertTo-SafeText $s.Title 80 -Inline), $state)
    }
}

function Invoke-Batch {
    $queue = Get-Queue
    $started = Get-Date
    $res = @{ Posted = 0; Skipped = 0; Failed = 0; Held = $false; HeldWhy = ''; Notes = @(); SkipLines = @() }
    $llm = if ($LlmScript) { $LlmScript } elseif ($env:FOXGLOVE_LOCAL_LLM) { $env:FOXGLOVE_LOCAL_LLM } else { Join-Path $PSScriptRoot 'local-llm.ps1' }
    $roots = Get-InputRoots $AllowRoot
    $work = Join-Path (Get-OpsDir) 'local-queue'
    New-Item -ItemType Directory -Force $work | Out-Null
    $ran = 0; $serverWasUp = $null; $killed = $false
    # #1959: every skipped issue is decided and named up front, so none is lost to an early stop (a hold, a cap).
    $todo = New-Object System.Collections.Generic.List[object]
    foreach ($s in $queue) {
        $plan = Get-JobPlan $s $roots
        if ($plan.Why) {
            $res.Skipped++; $res.Notes += "#$($s.Number) skipped: $($plan.Why)"
            $res.SkipLines += "Local queue skipped #$($s.Number): $($plan.Why)."
        } else { $todo.Add(@{ Spec = $s; In = $plan.In }) }
    }
    $idx = 0
    try {
        foreach ($t in $todo) {
            $s = $t.Spec; $in = $t.In
            $idx++
            if ($ran -ge $MaxJobs) { $res.Notes += "max jobs ($MaxJobs) reached"; $idx--; break }
            $left = [int]($BatchTimeoutSec - ((Get-Date) - $started).TotalSeconds)
            if ($left -le 30) { $res.Notes += 'batch time cap reached'; $idx--; break }
            $hold = Get-GamingHold $res
            if ($hold) { $res.Held = $true; $res.HeldWhy = $hold; $idx--; break }
            # The GPU lock for the whole job, the Workbench's own lock: one try, no wait. Held = the batch holds.
            $lock = Enter-GpuLock $GpuLock 'local-queue'
            if (-not $lock.Fs) { $res.Held = $true; $res.HeldWhy = "Paused: $($lock.Why). Run this again when it is done."; $idx--; break }
            try {
                $ownId = "local-queue-$PID-$($ran + 1)"
                # Read after the lock is ours: what is loaded, and (first job) whether the server was up. A tool that
                # answered means up, whatever the probe said.
                $loaded = Get-Loaded
                if ($null -eq $serverWasUp) { $serverWasUp = ($loaded.Answered -or (Test-ServerUp)) }
                $gate = Get-JobGate $loaded (Read-WorkbenchIds (Get-WorkbenchRecordPath)) $Model (Test-WrapperOwnsIdentifier $llm) "local-queue-$PID-"
                if ($gate.Hold) { $res.Held = $true; $res.HeldWhy = $gate.Hold; $idx--; break }
                $ran++
                if ($in) {
                    # The plan resolved the path earlier; look again right before the read (a link or swap since then).
                    $again = Resolve-JobInput $s.Input $roots
                    if ($again.Why -or $again.Path -ne $in) { $res.Skipped++; $res.Notes += "#$($s.Number) skipped: input: changed or refused when it was read"; $ran--; continue }
                }
                $material = if ($in) { Read-Material $in $s.Type } else { '' }
                $pf = Join-Path $work "job-$($s.Number).in.txt"; $of = Join-Path $work "job-$($s.Number).out.txt"
                Remove-Item $of -ErrorAction SilentlyContinue
                [IO.File]::WriteAllText($pf, (New-JobPrompt $s $material), (New-Object Text.UTF8Encoding $false))
                $cap = [Math]::Min($JobTimeoutSec, $left)
                # The wrapper's own name for its load, the word that the lock is already ours, and (only for someone
                # else's load of our model) the identifier to use as it is. It unloads nothing it didn't load.
                $env:FOXGLOVE_LLM_IDENTIFIER = $ownId
                $env:FOXGLOVE_GPU_LOCK_HELD = [string]$PID
                if ($gate.UseLoaded) { $env:FOXGLOVE_LLM_USE_LOADED = $gate.UseLoaded } else { Remove-Item Env:FOXGLOVE_LLM_USE_LOADED -ErrorAction SilentlyContinue }
                try {
                    $r = Invoke-Hard (Get-Command powershell).Source @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $llm,
                        '-PromptFile', $pf, '-OutFile', $of, '-Model', $Model, '-TimeoutSec', [string][Math]::Min(300, $cap), '-Task', "local-queue:$($s.Type)") $cap
                } finally { Remove-Item Env:FOXGLOVE_LLM_IDENTIFIER, Env:FOXGLOVE_GPU_LOCK_HELD, Env:FOXGLOVE_LLM_USE_LOADED -ErrorAction SilentlyContinue }
                $tn = Get-TokenNote $r.Out $s.Number
                if ($tn) { $res.Notes += $tn }   # digits and n/a only (the regex above), so nothing untrusted reaches the summary
                # Whatever happened, only our own load can be left behind; after a kill or a game its own unload may not have run.
                Remove-OwnLoad $ownId ($r.Code -eq -1 -or $r.Code -eq 3)
                if ($r.Code -eq 3) { $res.Held = $true; $res.HeldWhy = Get-HoldWords ([string]$r.Out); $idx--; break }
                # The wrapper's own holds (4: the GPU lock, 5: a Workbench model loaded) are holds, not failures.
                if ($r.Code -eq 4) { $res.Held = $true; $res.HeldWhy = 'Paused: another job has the GPU. Run this again when it is done.'; $idx--; break }
                if ($r.Code -eq 5) { $res.Held = $true; $res.HeldWhy = 'Paused: the Workbench is using the local model. Run this again when it is done.'; $idx--; break }
                if ($r.Code -eq 6) {
                    # #1957: the model spent the whole token cap thinking and wrote no text. Nothing is posted.
                    $res.Failed++; $res.Notes += "#$($s.Number) no answer: thinking used the cap (set think = false or a bigger max_tokens for '$($s.Type)' in tools\local-jobs.toml)"
                    continue
                }
                if ($r.Code -eq -1) {
                    $killed = $true; $res.Failed++; $res.Notes += "#$($s.Number) killed at the $cap s cap"
                    Stop-ServerIfOurs ([bool]$serverWasUp)
                    continue
                }
                if ($r.Code -ne 0 -or -not (Test-Path $of) -or -not ([IO.File]::ReadAllText($of).Trim())) {
                    $res.Failed++; $res.Notes += "#$($s.Number) model run failed ($($r.Code))"; continue
                }
                $cf = Join-Path $work "job-$($s.Number).comment.md"
                # #1957: the line limits of the type (data). Over: marked in the draft, named in the summary; never cut, never re-run.
                $draft = [IO.File]::ReadAllText($of)
                if (Get-Command Get-LocalJobSettings -ErrorAction SilentlyContinue) {
                    $js = Get-LocalJobSettings "local-queue:$($s.Type)"
                    $lim = Add-LineLimitMark $draft $js.MaxLines $js.MaxLineChars
                    if ($lim.Over) { $draft = $lim.Text; $res.Notes += "#$($s.Number) over the line limit: $($lim.Why)" }
                }
                [IO.File]::WriteAllText($cf, (Format-Comment $draft $Model), (New-Object Text.UTF8Encoding $false))
            } finally { Exit-GpuLock $lock }
            $c = Invoke-Hard $Gh @('issue', 'comment', "$($s.Number)", '-R', $Repo, '-F', $cf) 60
            if ($c.Code -ne 0) { $res.Failed++; $res.Notes += "#$($s.Number) comment failed ($($c.Code))"; continue }
            $l = Invoke-Hard $Gh @('issue', 'edit', "$($s.Number)", '-R', $Repo, '--add-label', 'local-review') 60
            if ($l.Code -ne 0) { $res.Notes += "#$($s.Number) commented but label failed ($($l.Code))" }
            $res.Posted++
        }
    } finally {
        Remove-Item (Join-Path $work 'job-*') -ErrorAction SilentlyContinue
    }
    # Issues that were runnable but not reached (a hold, a cap): named too, as not run, never as skipped.
    for ($k = $idx; $k -lt $todo.Count; $k++) {
        $n = $todo[$k].Spec.Number
        $res.Notes += "#${n} not run: not ready (batch stopped early)"
        $res.SkipLines += "Local queue did not run #${n}: not ready (batch stopped early); it stays queued for the next run."
    }
    $res
}

if ($MyInvocation.InvocationName -ne '.') {
    . (Join-Path $OpsScripts 'ops-common.ps1')
    if ($List) { Show-Plan (Get-Queue); exit 0 }
    if ($DryRun) {
        Show-Plan (Get-Queue)
        $hold = Get-GamingHold $null
        Write-Host $(if ($hold) { "dry run: would hold, $hold" } else { "dry run: no game, would run (caps: $JobTimeoutSec s/job, $BatchTimeoutSec s batch, $MaxJobs jobs)" })
        exit 0
    }
    # The game checks are ours (exit 0 with "held" instead of the ops exit 3); the watchdog is a backstop above the batch cap.
    Start-OpsJob -Name 'local-queue' -TimeLimitSec ($BatchTimeoutSec + 120) -SkipGameCheck
    $startRes = @{ Notes = @() }
    $hold = Get-GamingHold $startRes
    if ($hold) { Stop-OpsJob -Status 'held' -Text (@($hold) + $startRes.Notes -join '; ') -Code 0 }
    $script:HubNoted = $false   # the batch notes a can't-tell once more, in its own summary
    $r = Invoke-Batch
    foreach ($l in $r.SkipLines) { Write-Host $l }   # comment-ready: one line per skipped issue, with its reason
    $note = "posted $($r.Posted), skipped $($r.Skipped), failed $($r.Failed)" + $(if ($r.Notes.Count) { '; ' + ($r.Notes -join '; ') } else { '' })
    if ($r.Held) { Stop-OpsJob -Status 'held' -Text "$($r.HeldWhy); $note" -Code 0 }
    if ($r.Failed) { Stop-OpsJob -Status 'warn' -Text $note -Code 1 }
    Stop-OpsJob -Status 'ok' -Text $note
}
