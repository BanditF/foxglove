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
