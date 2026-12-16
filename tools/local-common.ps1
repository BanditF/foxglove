# MIT. Shared by tools\local-llm.ps1 and tools\local-queue.ps1 (#1832): where LM Studio's command-line tool and
# server are. They are data, not code: the Workbench's runtime file (crates\hideout-workbench\runtimes\lm-studio.toml,
# keys `lms` and `address`) is the one place, so a PC with LM Studio elsewhere changes one line. The GPU lock's path is named
# in arbiter.toml beside it (key `gpu_lock`, #1874), the one place for the card's paths.
# Dot-source it. Read-only; starts nothing.
#
#   Get-LmStudioRuntime  -> @{ Lms; Address; GpuLock; Source }
#     Lms     the lms.exe path: env FOXGLOVE_LMS, else the file's `lms` (%NAME% expanded), else %USERPROFILE%\.lmstudio\bin\lms.exe
#     Address the server's base address, this PC only (127.0.0.1, localhost or [::1]); a value that is not, or is missing,
#             is the built-in http://127.0.0.1:1234 (the same-user boundary the file's own comment states)
#     GpuLock the Workbench's GPU lock file: `gpu_lock` of arbiter.toml in the runtime file's folder; a `gpu_lock` line still
#             in the runtime file (an older copy) wins; else the built-in default. Its built-in default is the Workbench's own file: a different
#             lock would not exclude the Workbench.
#     Source  where the values came from, in words (for -ShowConfig and the tests)
#   The file is: -TomlPath, else env FOXGLOVE_LM_RUNTIME_TOML, else crates\hideout-workbench\runtimes\lm-studio.toml
#   in the checkout this script sits in. Only the file's top-level keys (before its first [table]) are read.
#
# Default-deny: the env overrides FOXGLOVE_LMS and FOXGLOVE_LM_RUNTIME_TOML are honoured only under FOXGLOVE_TEST_MODE
# (any non-empty value, as scripts\ops\test-guard.ps1 does); otherwise each is ignored, with one line saying so.

$script:LocalCommonDir = $PSScriptRoot
$script:OverrideNoted = @{}

function Test-OverrideMode { -not [string]::IsNullOrEmpty($env:FOXGLOVE_TEST_MODE) }

# An override variable's value when test mode allows it, else $null (and, once per variable, one line saying it is ignored).
function Get-Override([string]$Name) {
    $v = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrEmpty($v)) { return $null }
    if (Test-OverrideMode) { return $v }
    if (-not $script:OverrideNoted[$Name]) {
        $script:OverrideNoted[$Name] = $true
        Write-Host "local-common: ignoring $Name (it is honoured only under FOXGLOVE_TEST_MODE)"
    }
    $null
}

function Read-TomlTopString([string[]]$Lines, [string]$Key) {
    foreach ($l in $Lines) {
        if ($l -match '^\s*\[') { break }
        $m = [regex]::Match($l, '^\s*' + [regex]::Escape($Key) + '\s*=\s*(?:''([^'']*)''|"((?:[^"\\]|\\.)*)")\s*(?:#.*)?$')
        if ($m.Success) {
            if ($m.Groups[1].Success) { return $m.Groups[1].Value }
            return ($m.Groups[2].Value -replace '\\(.)', '$1')
        }
    }
    $null
}

function Get-LmStudioRuntime([string]$TomlPath) {
    $lms = if ($env:USERPROFILE) { Join-Path $env:USERPROFILE '.lmstudio\bin\lms.exe' } else { '.lmstudio\bin\lms.exe' }
    $address = 'http://127.0.0.1:1234'
    $gpuLock = 'C:\AI\config\arete-gpu.lock'
    $source = 'built-in default'
    if (-not $TomlPath) { $TomlPath = Get-Override 'FOXGLOVE_LM_RUNTIME_TOML' }
    if (-not $TomlPath -and $script:LocalCommonDir) { $TomlPath = Join-Path $script:LocalCommonDir '..\crates\hideout-workbench\runtimes\lm-studio.toml' }
    if ($TomlPath -and (Test-Path -LiteralPath $TomlPath -PathType Leaf)) {
        try {
            $lines = [IO.File]::ReadAllLines($TomlPath, [Text.Encoding]::UTF8)
            $v = Read-TomlTopString $lines 'lms'
            if ($v) { $lms = [Environment]::ExpandEnvironmentVariables($v); $source = $TomlPath }
            $g = Read-TomlTopString $lines 'gpu_lock'
            if (-not $g) {
                $arb = Join-Path (Split-Path -Parent $TomlPath) 'arbiter.toml'
                if (Test-Path -LiteralPath $arb -PathType Leaf) {
                    $g = Read-TomlTopString ([IO.File]::ReadAllLines($arb, [Text.Encoding]::UTF8)) 'gpu_lock'
                }
            }
            if ($g) { $gpuLock = [Environment]::ExpandEnvironmentVariables($g); $source = $TomlPath }
            $a = Read-TomlTopString $lines 'address'
            if ($a -and $a.TrimEnd('/') -match '^http://(127\.0\.0\.1|localhost|\[::1\]):\d{1,5}$') { $address = $a.TrimEnd('/'); $source = $TomlPath }
        } catch { }
    }
    $envLms = Get-Override 'FOXGLOVE_LMS'
    if ($envLms) { $lms = $envLms; $source = "$source + env FOXGLOVE_LMS" }
    @{ Lms = $lms; Address = $address; GpuLock = $gpuLock; Source = $source }
}

# --- per-job-type settings (#1957) -------------------------------------------------------------------------------
# tools\local-jobs.toml is the data: [defaults] and one [<job type>] table each. Read-only.
#   Get-LocalJobSettings <type> [-TomlPath]  -> @{ Think; MaxTokens; NoThinkMethod; MaxLines; MaxLineChars; Source }   (MaxLines, MaxLineChars 0 = no limit)
# The file is -TomlPath, else env FOXGLOVE_LOCAL_JOBS_TOML (test mode only, like the other overrides), else the one next to
# this script. A missing or odd value falls back to the built-in: think on, 2048 tokens, method 'both'. A task name
# "local-queue:<type>" is the type after the colon.
function Read-LocalJobsToml([string]$Path) {
    $tables = @{}
    $cur = $null
    foreach ($l in [IO.File]::ReadAllLines($Path, [Text.Encoding]::UTF8)) {
        $t = $l.Trim()
        if (-not $t -or $t.StartsWith('#')) { continue }
        $h = [regex]::Match($t, '^\[\s*([A-Za-z0-9_.-]+)\s*\]\s*(?:#.*)?$')
        if ($h.Success) { $cur = $h.Groups[1].Value; if (-not $tables.ContainsKey($cur)) { $tables[$cur] = @{} }; continue }
        $m = [regex]::Match($t, '^([A-Za-z_]+)\s*=\s*(?:"([^"]*)"|(true|false)|(\d{1,6}))\s*(?:#.*)?$')
        if ($m.Success -and $cur) {
            $v = if ($m.Groups[2].Success) { $m.Groups[2].Value } elseif ($m.Groups[3].Success) { $m.Groups[3].Value -eq 'true' } else { [int]$m.Groups[4].Value }
            $tables[$cur][$m.Groups[1].Value] = $v
        }
    }
    $tables
}

function Get-LocalJobSettings([string]$Type, [string]$TomlPath) {
    $s = @{ Think = $true; MaxTokens = 2048; NoThinkMethod = 'both'; MaxLines = 0; MaxLineChars = 0; Source = 'built-in default' }
    if (-not $TomlPath) { $TomlPath = Get-Override 'FOXGLOVE_LOCAL_JOBS_TOML' }
    if (-not $TomlPath -and $script:LocalCommonDir) { $TomlPath = Join-Path $script:LocalCommonDir 'local-jobs.toml' }
    if ($Type -match '^[^:]*:(.+)$') { $Type = $Matches[1] }
    if ($TomlPath -and (Test-Path -LiteralPath $TomlPath -PathType Leaf)) {
        try {
            $tables = Read-LocalJobsToml $TomlPath
            foreach ($name in 'defaults', $Type) {
                if (-not $name -or -not $tables.ContainsKey($name)) { continue }
                $t = $tables[$name]
                if ($t.ContainsKey('think') -and $t['think'] -is [bool]) { $s.Think = $t['think'] }
                if ($t.ContainsKey('max_tokens') -and $t['max_tokens'] -is [int] -and $t['max_tokens'] -ge 64 -and $t['max_tokens'] -le 32768) { $s.MaxTokens = $t['max_tokens'] }
                if ($t.ContainsKey('max_lines') -and $t['max_lines'] -is [int] -and $t['max_lines'] -ge 1 -and $t['max_lines'] -le 1000) { $s.MaxLines = $t['max_lines'] }
                if ($t.ContainsKey('max_line_chars') -and $t['max_line_chars'] -is [int] -and $t['max_line_chars'] -ge 20 -and $t['max_line_chars'] -le 5000) { $s.MaxLineChars = $t['max_line_chars'] }
                if ($t.ContainsKey('no_think_method') -and @('soft', 'template', 'both') -contains $t['no_think_method']) { $s.NoThinkMethod = $t['no_think_method'] }
            }
            $s.Source = $TomlPath
        } catch { }
    }
    $s
}

# #1957: the line limit of a job type, checked after the reply (one pass: nothing is cut and nothing is re-run). Pure.
# Two limits, both optional (0 = none): $MaxLines non-empty lines, and $MaxChars characters on any one line (the width a
# reader sees once a long line wraps). The cut marker and an earlier over-limit mark are not the model's lines. Over either:
# the text gets 'over the line limit: <N lines (limit M)>; <W lines over K characters (longest C)>' as its first line.
# Returns @{ Text; Lines; Over; Why } (Why = the text after 'over the line limit: ', digits only).
function Add-LineLimitMark([string]$Text, [int]$MaxLines, [int]$MaxChars = 0) {
    $mark = '^over the line limit: '
    $n = 0; $wide = 0; $longest = 0
    foreach ($l in ($Text -split "`r?`n")) {
        $t = $l.Trim()
        if ($t -and $t -ne $script:CutMarker -and $t -notmatch $mark) {
            $n++
            if ($t.Length -gt $longest) { $longest = $t.Length }
            if ($MaxChars -ge 1 -and $t.Length -gt $MaxChars) { $wide++ }
        }
    }
    $parts = @()
    if ($MaxLines -ge 1 -and $n -gt $MaxLines) { $parts += "$n lines (limit $MaxLines)" }
    if ($wide) { $parts += "$wide lines over $MaxChars characters (longest $longest)" }
    $first = @(($Text -split "`r?`n") | Where-Object { $_.Trim() } | Select-Object -First 1)
    $why = $parts -join '; '
    if (-not $parts.Count -or ($first.Count -and $first[0].Trim() -match $mark)) { return @{ Text = $Text; Lines = $n; Over = [bool]$parts.Count; Why = $why } }
    @{ Text = "over the line limit: $why`n" + $Text; Lines = $n; Over = $true; Why = $why }
}

# The chat request for one prompt. Pure. With thinking off: soft = "/no_think" first line of the prompt, template =
# chat_template_kwargs.enable_thinking = false, both = both. Qwen3.x servers also get reasoning_effort = none (found 11/13).
#   $ReqModel  the name the request asks the server for (an identifier such as local-queue-<pid>-<n>)
#   $ModelKey  the model's own key (qwen/qwen4-35b-a3b): the model-specific fields are decided by this, never by the request name
# The soft switch is only ever the FIRST line: any /think or /no_think token inside the prompt (issue text and input are
# untrusted; Qwen3 obeys the last one) is removed first, so the prompt cannot turn thinking back on.
function New-ChatBody([string]$ReqModel, [string]$ModelKey, [string]$System, [string]$Prompt, [int]$MaxTokens, [bool]$Think, [string]$Method = 'both') {
    $user = $Prompt
    $body = [ordered]@{ model = $ReqModel; messages = $null; temperature = 0.2; max_tokens = $MaxTokens; stream = $false }
    if (-not $Think) {
        if (@('soft', 'both') -contains $Method) {
            $user = [regex]::Replace($user, '(?i)(?<!\S)/(?:no_)?think\b', '')
            $user = "/no_think`n" + $user
        }
        # Only Qwen3-class templates know the switch (and reasoning_effort).
        if ($ModelKey -match 'qwen3|qwen4') {
            if (@('template', 'both') -contains $Method) { $body.chat_template_kwargs = @{ enable_thinking = $false } }
            if ($ModelKey -match 'qwen3') { $body.reasoning_effort = 'none' }
        }
    }
    $body.messages = @(@{ role = 'system'; content = $System }, @{ role = 'user'; content = $user })
    $body
}

# The answer in a chat reply. Pure. @{ Text; Why } : Why is $null when there is text, else the plain-words reason there is
# none. finish_reason "length" with no text left after the reasoning is "thinking used the cap" (#1957: Qwen4 spent all 6000
# tokens thinking in about 41 s and wrote nothing); an unclosed <think> block is the same.
function Get-ChatAnswer($Reply) {
    $choice = $null
    if ($Reply -and $Reply.choices) { $choice = @($Reply.choices)[0] }
    $text = if ($choice -and $choice.message) { [string]$choice.message.content } else { '' }
    $finish = if ($choice) { [string]$choice.finish_reason } else { '' }
    $open = $text -match '<think>' -and $text -notmatch '</think>'
    if ($text -match '(?s)</think>\s*(.*)$') { $text = $Matches[1] }
    if ($open) { $text = '' }
    if ($text.Trim()) { return @{ Text = $text; Why = $null; Truncated = ($finish -eq 'length') } }
    if ($finish -eq 'length') { return @{ Text = ''; Why = 'no answer: thinking used the cap' } }
    @{ Text = ''; Why = 'no answer: the model returned no text' }
}

# The first line of a draft that was cut at the token cap (the wrapper puts it at the TOP so the queue's 19-line cut keeps it).
$script:CutMarker = '(cut at the cap: the model ran out of tokens, so this draft is incomplete)'

# --- untrusted text going into a comment or a summary (#1960 review) ---------------------------------------------------
# ConvertTo-SafeText <text> [-Max n] [-Inline]
#   Defuses what GitHub turns into a notification, a link or a cross-reference, keeping the text readable:
#   an @name or @org/team, a #N, and a URL (http://, https://, www.) are each wrapped in backticks (a code span never
#   notifies, links or references); backticks inside the text become '; [ and ] become ( and ); control characters,
#   including ESC, are dropped (a tab stays). -Inline also folds all whitespace to single spaces. -Max cuts to n
#   characters first (and says so with ...). Nothing in the text is ever run or expanded.
function ConvertTo-SafeText([string]$Text, [int]$Max = 0, [switch]$Inline) {
    if ($null -eq $Text) { return '' }
    $t = $Text
    if ($Inline) { $t = [regex]::Replace($t, '\s+', ' ').Trim() }
    $t = [regex]::Replace($t, '[\x00-\x08\x0B\x0C\x0E-\x1F\x7F]', '')
    if ($Max -gt 0 -and $t.Length -gt $Max) { $t = $t.Substring(0, $Max) + '...' }
    # Brackets: only a markdown link or image, [text](url) or [text][ref], is defused (its [ ] become ( )), and not inside a
    # backtick span. Code, regexes and attributes ([a-z0-9-]{1,32}, #[cfg(windows)], a[0]) keep their brackets (#1957).
    $linkRe = '!?\[((?:[^\[\]\r\n]|\[[^\[\]\r\n]*\])*)\]([\(\[][^\)\]\r\n]*[\)\]])'
    $defuse = { param($m) $rest = $m.Groups[2].Value; if ($rest[0] -eq '[') { $rest = '(' + $rest.Substring(1, $rest.Length - 2) + ')' }; '(' + $m.Groups[1].Value + ')' + $rest }
    $t = (([regex]::Split($t, '(`[^`\r\n]*`)') | ForEach-Object { if ($_.Length -ge 2 -and $_[0] -eq [char]96 -and $_[$_.Length - 1] -eq [char]96) { $_ } else { [regex]::Replace($_, $linkRe, $defuse) } }) -join '')
    $t = $t.Replace('`', "'")
    [regex]::Replace($t, '(?i)(https?://[^\s''"<>)]+|www\.[^\s''"<>)]+|(?<!\w)@[A-Za-z0-9_][A-Za-z0-9_/.-]*|#\d+)', { param($m) '`' + $m.Value + '`' })
}

# --- the default model, from data (#1957 follow-up) ----------------------------------------------------------------------
# Get-LocalDefaultModel [-TomlPath] -> @{ Model; Fallback; Source }
#   The Workbench's model list (crates\hideout-workbench\models.toml) names the models on this PC, first choice first. The
#   default is the first [[model]] of runtime lm-studio, kind chat, whose name is a Qwen; the fallback is the next one. A
#   missing or odd file gives the built-ins (qwen/qwen4-35b-a3b, qwen/qwen3.8-27b, the standing default in docs/local-compute.md).
#   The file is -TomlPath, else env FOXGLOVE_MODELS_TOML (test mode only), else the one in the checkout this script sits in.
function Get-LocalDefaultModel([string]$TomlPath) {
    $r = @{ Model = 'qwen/qwen4-35b-a3b'; Fallback = 'qwen/qwen3.8-27b'; Source = 'built-in default' }
    if (-not $TomlPath) { $TomlPath = Get-Override 'FOXGLOVE_MODELS_TOML' }
    if (-not $TomlPath -and $script:LocalCommonDir) { $TomlPath = Join-Path $script:LocalCommonDir '..\crates\hideout-workbench\models.toml' }
    if ($TomlPath -and (Test-Path -LiteralPath $TomlPath -PathType Leaf)) {
        try {
            $names = New-Object System.Collections.Generic.List[string]
            $cur = $null
            $flush = { if ($cur -and $cur.runtime -eq 'lm-studio' -and $cur.kind -eq 'chat' -and $cur.name -match '^qwen/[A-Za-z0-9._:@-]{1,100}$') { $names.Add($cur.name) } }
            foreach ($l in [IO.File]::ReadAllLines($TomlPath, [Text.Encoding]::UTF8)) {
                $t = $l.Trim()
                if ($t -match '^\[\[\s*model\s*\]\]') { & $flush; $cur = @{}; continue }
                if ($t -match '^\[') { & $flush; $cur = $null; continue }
                if ($cur -ne $null) {
                    $m = [regex]::Match($t, '^(runtime|kind|name)\s*=\s*"([^"]*)"\s*(?:#.*)?$')
                    if ($m.Success) { $cur[$m.Groups[1].Value] = $m.Groups[2].Value }
                }
            }
            & $flush
            if ($names.Count -ge 1) { $r.Model = $names[0]; $r.Source = $TomlPath; if ($names.Count -ge 2) { $r.Fallback = $names[1] } }
        } catch { }
    }
    $r
}

# --- token usage (#1957 follow-up) ---------------------------------------------------------------------------------------
# Get-ChatUsage <reply> -> @{ Prompt; Completion; Reasoning } : whole numbers from the reply's `usage` field only
#   (usage.prompt_tokens, usage.completion_tokens, usage.completion_tokens_details.reasoning_tokens); a missing or odd value is
#   $null. Never reads reasoning_content or any text. Format-ChatUsage gives "prompt=P completion=C reasoning=R" ("n/a" for $null).
function ConvertTo-TokenCount($v) {
    if ($null -eq $v) { return $null }
    $n = 0L
    if ([long]::TryParse([string]$v, [ref]$n) -and $n -ge 0) { return $n }
    $null
}
function Get-ChatUsage($Reply) {
    $u = if ($Reply) { $Reply.usage } else { $null }
    $d = if ($u) { $u.completion_tokens_details } else { $null }
    @{ Prompt = if ($u) { ConvertTo-TokenCount $u.prompt_tokens } else { $null }
       Completion = if ($u) { ConvertTo-TokenCount $u.completion_tokens } else { $null }
       Reasoning = if ($d) { ConvertTo-TokenCount $d.reasoning_tokens } else { $null } }
}
function Format-ChatUsage($Usage) {
    $f = { param($v) if ($null -eq $v) { 'n/a' } else { [string]$v } }
    "prompt=$(& $f $Usage.Prompt) completion=$(& $f $Usage.Completion) reasoning=$(& $f $Usage.Reasoning)"
}
