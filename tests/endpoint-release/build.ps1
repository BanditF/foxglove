# endpoint-release (#2093) on Windows with MSVC (Build Tools 2022): builds
# widgets/endpoint_release.c into the host test and runs it. run.sh is the same with gcc (CI).
#   powershell -File tests/endpoint-release/build.ps1 [-Out <dir>]
param([string]$Out = "")
$ErrorActionPreference = "Stop"
$here = $PSScriptRoot
$root = Resolve-Path (Join-Path $here "..\..")
$widgets = Join-Path $root "boards\shields\nice_view_custom\widgets"
if (-not $Out) { $Out = Join-Path $root "target\endpoint-release" }
New-Item -ItemType Directory -Force $Out | Out-Null
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & "$vswhere" -latest -products "*" -property installationPath
$vcvars = Join-Path $vs "VC\Auxiliary\Build\vcvars64.bat"
$env:PATH = "$(Split-Path $vswhere);$env:PATH" # vcvars64.bat calls vswhere.exe by name
# vcvars64.bat starts a `powershell -Command iex ...` for its telemetry; with no console around that is a window.
$env:VSCMD_SKIP_SENDTELEMETRY = "1"
# cmd /c with CreateNoWindow, as tests/relay-sim/build.ps1: a console of its own stays hidden.
function Invoke-HiddenCmd([string]$Line) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = Join-Path $env:SystemRoot "System32\cmd.exe"
    $psi.Arguments = '/c "' + $Line + '"'
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    $err = $p.StandardError.ReadToEndAsync()
    $out = $p.StandardOutput.ReadToEnd()
    $p.WaitForExit()
    if ($out) { Write-Host $out.TrimEnd() }
    if ($err.Result) { Write-Host $err.Result.TrimEnd() }
    $global:LASTEXITCODE = $p.ExitCode
}
$exe = Join-Path $Out "endpoint-release.exe"
$cmd = "call `"$vcvars`" >nul && cd /d `"$Out`" && cl /nologo /std:c11 /Zc:preprocessor /W3 /WX /Od /I`"$here\include`" /I`"$widgets`" `"$here\main.c`" /Fe`"$exe`""
Invoke-HiddenCmd $cmd
if ($LASTEXITCODE -ne 0) { throw "endpoint-release: build failed" }
Invoke-HiddenCmd "`"$exe`""
if ($LASTEXITCODE -ne 0) { throw "endpoint-release: a case failed" }
