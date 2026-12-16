# MIT. The one "busy" check (#1994): measured GPU and CPU load against ONE threshold file, shared by
# scripts\ops\game-check.ps1 and tools\local-llm.ps1 (dot-source it; it runs nothing by itself).
#
# Words (docs/local-compute.md): "held" = Gaming mode is on, or a game process runs. "busy" = no game, but the
# measured GPU or CPU load is over the threshold. Both stop compute work the same way (exit 3); the printed
# reason tells them apart: `held: game running (foo.exe)` / `busy: GPU 62%` / `busy: CPU 91%`.
#
# Threshold data: scripts\ops\games.json, keys gpuBusyPercent (40) and cpuBusyPercent (85). A missing, odd or
# out-of-range value is the built-in default, never 0 (0 would call everything busy) and never 101.
#
# One-shot reads, no loop and no timer: nvidia-smi once, Win32_Processor.LoadPercentage once (the CPU load of
# about the last second, in every Windows language). Both run hidden. A read that fails is $null, NEVER 0 %:
# the caller says "could not measure" and does not claim the PC is idle. The conservative choice is the
# one game-check always had: an unreadable load does not hold work by itself (a PC without an NVIDIA card must
# not be held forever), and it is said out loud.
#
# Test hooks (the same ones game-check has): FOXGLOVE_OPS_GPU_UTIL / FOXGLOVE_OPS_CPU_UTIL = the percent, or any
# non-number for "the read failed". When any of FOXGLOVE_OPS_GAME_PATHS / _GPU_UTIL / _CPU_UTIL is set, the real
# tools are never run and a reading that is not set is a failed read.

$script:BusyDefaults = @{ Gpu = 40; Cpu = 85 }

function Test-BusyHooks { [bool]($env:FOXGLOVE_OPS_GAME_PATHS -or $env:FOXGLOVE_OPS_GPU_UTIL -or $env:FOXGLOVE_OPS_CPU_UTIL) }

function ConvertTo-BusyPercent($v, [int]$Default) {
    $n = 0
    if ($null -ne $v -and [int]::TryParse([string]$v, [ref]$n) -and $n -ge 1 -and $n -le 100) { return $n }
    $Default
}

# @{ Gpu; Cpu } from the threshold file ($List is its parsed JSON, or $null).
function Get-BusyThresholds($List) {
    @{ Gpu = (ConvertTo-BusyPercent $(if ($List) { $List.gpuBusyPercent }) $script:BusyDefaults.Gpu)
       Cpu = (ConvertTo-BusyPercent $(if ($List) { $List.cpuBusyPercent }) $script:BusyDefaults.Cpu) }
}

# A hook value: $null when unset or not a number.
function ConvertFrom-BusyHook([string]$v) {
    $n = 0
    if ($v -and [int]::TryParse($v.Trim(), [ref]$n) -and $n -ge 0 -and $n -le 100) { return $n }
    $null
}

# GPU percent (highest of the cards) or $null.
function Get-GpuUtil {
    if (Test-BusyHooks) { return (ConvertFrom-BusyHook $env:FOXGLOVE_OPS_GPU_UTIL) }
    try {
        $smi = Get-Command nvidia-smi -ErrorAction SilentlyContinue
        if (-not $smi) { return $null }
        $best = $null
        foreach ($line in @(& $smi.Source --query-gpu=utilization.gpu --format=csv,noheader,nounits 2>$null)) {
            $n = 0
            if ([int]::TryParse(([string]$line).Trim(), [ref]$n) -and $n -ge 0 -and $n -le 100) { if ($null -eq $best -or $n -gt $best) { $best = $n } }
        }
        return $best
    } catch { return $null }
}

# CPU percent (average over the processors) or $null.
function Get-CpuUtil {
    if (Test-BusyHooks) { return (ConvertFrom-BusyHook $env:FOXGLOVE_OPS_CPU_UTIL) }
    try {
        $v = @(Get-CimInstance -ClassName Win32_Processor -ErrorAction Stop | ForEach-Object { $_.LoadPercentage } | Where-Object { $null -ne $_ })
        if (-not $v.Count) { return $null }
        return [int][Math]::Round(($v | Measure-Object -Average).Average)
    } catch { return $null }
}

# The one comparison. $Gpu / $Cpu may be $null (not measured). Returns @{ Busy = 'busy: GPU 62%' | $null; Unmeasured = @('GPU', ...) }.
# `-ge`: a load AT the threshold is busy (the 40 % rule game-check always had).
function Get-BusyState($Gpu, $Cpu, $Th) {
    $parts = @(); $miss = @()
    if ($null -eq $Gpu) { $miss += 'GPU' } elseif ([int]$Gpu -ge [int]$Th.Gpu) { $parts += "GPU $Gpu%" }
    if ($null -eq $Cpu) { $miss += 'CPU' } elseif ([int]$Cpu -ge [int]$Th.Cpu) { $parts += "CPU $Cpu%" }
    @{ Busy = $(if ($parts.Count) { 'busy: ' + ($parts -join ', ') } else { $null }); Unmeasured = $miss }
}

# The plain sentence for a load that could not be read.
function Get-UnmeasuredWords([string[]]$Names) {
    if (-not $Names -or -not $Names.Count) { return $null }
    "could not measure $($Names -join ' and '); not treating it as idle or as busy"
}
