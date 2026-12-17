# MIT. Window-free tests for tools/comfyui-install.ps1 (G4a). Fakes only: a local zip, a fake uv.cmd, scratch
# folders under the worktree's target folder (never %TEMP%, never C:\AI). No network is touched: the script's
# online paths are not exercised (a refusal happens before any connection), no real uv, no Python, no ComfyUI.
# Test mode (FOXGLOVE_TEST_MODE=1, set below; scripts\ops\test-guard.ps1, #1855): the script refuses every host that is
# not a fake. The guard proofs run copies of the script whose network call is also cut off, so they cannot reach a host even if the guard were broken.
# Run by check.ps1. Exit 0 if all pass.
#   powershell -File scripts\ops\test-comfyui-install.ps1
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
. (Join-Path $here 'ops-common.ps1')   # Invoke-HiddenText: every child below runs with no console window
. (Join-Path $here 'test-guard.ps1')
$env:FOXGLOVE_TEST_MODE = '1'   # before anything else: from here on the script under test can name only a fake host
$repo = [IO.Path]::GetFullPath((Join-Path $here '..\..'))
$script = Join-Path $repo 'tools\comfyui-install.ps1'
$pinSrc = Join-Path $repo 'crates\hideout-workbench\runtimes\comfyui.toml'
$lock = Join-Path $repo 'crates\hideout-workbench\runtimes\comfyui-lock.txt'
$fails = 0
function Check([string]$name, $cond) {
    if ($cond) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:fails++ }
}
$scratchRoot = Join-Path $repo 'target\test-scratch'
New-Item -ItemType Directory -Force $scratchRoot | Out-Null
$tmp = Join-Path ([IO.Path]::GetFullPath($scratchRoot)) ('ci-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $tmp | Out-Null
$ps = (Get-Command powershell).Source
$utf8 = New-Object Text.UTF8Encoding($false)

# game-check: no game, quiet GPU (the same hooks test-ops.ps1 uses); the ops summary goes to scratch
$env:FOXGLOVE_OPS_DIR = Join-Path $tmp 'ops'
$env:FOXGLOVE_OPS_GAME_PATHS = 'C:\x\y.exe'; $env:FOXGLOVE_OPS_GPU_UTIL = '5'
$env:FAKE_UV_LOG = Join-Path $tmp 'uv.log'
$env:FAKE_UV_PY = Join-Path $tmp 'fakepy\python.exe'
$env:FAKE_UV_PIP_CODE = '0'
try {
    # ---- fakes ----
    New-Item -ItemType Directory (Join-Path $tmp 'fakepy') | Out-Null
    [IO.File]::WriteAllBytes($env:FAKE_UV_PY, [Text.Encoding]::ASCII.GetBytes('base interpreter'))
    $uvDir = Join-Path $tmp 'uv'; New-Item -ItemType Directory $uvDir | Out-Null
    Set-Content -Encoding ASCII (Join-Path $uvDir 'uv.cmd') "@echo off`r`npowershell -NoProfile -ExecutionPolicy Bypass -File `"%~dp0fake-uv.ps1`" %*`r`nexit /b %ERRORLEVEL%"
    Set-Content -Encoding UTF8 (Join-Path $uvDir 'fake-uv.ps1') @'
Add-Content -LiteralPath $env:FAKE_UV_LOG -Value ($args -join ' ')
if ($args[0] -eq '--version') { 'uv 0.12.15 (fake)'; exit 0 }
if ($args[0] -eq 'python') { $env:FAKE_UV_PY; exit 0 }
if ($args[0] -eq 'venv') {
    $d = $args[$args.Count - 1]
    New-Item -ItemType Directory -Force (Join-Path $d 'Scripts') | Out-Null
    Set-Content -Encoding ASCII (Join-Path $d 'Scripts\python.exe') 'launcher'
    Set-Content -Encoding ASCII (Join-Path $d 'pyvenv.cfg') ("home = " + (Split-Path -Parent $env:FAKE_UV_PY) + "`r`nversion_info = 3.12.10`r`n")
    exit 0
}
if ($args[0] -eq 'pip') { if ($env:FAKE_UV_PIP_CODE -ne '0') { 'error: not in the cache: aiohttp==3.14.3'; exit ([int]$env:FAKE_UV_PIP_CODE) }; exit 0 }
exit 1
'@
    $uv = Join-Path $uvDir 'uv.cmd'

    # the archive: a ComfyUI-shaped zip with a zip-slip entry and a reserved name
    $zip = Join-Path $tmp 'archive.zip'
    Add-Type -AssemblyName System.IO.Compression
    $zs = [IO.File]::Create($zip)
    $za = New-Object IO.Compression.ZipArchive($zs, [IO.Compression.ZipArchiveMode]::Create)
    function Add-Entry([string]$name, [string]$text) {
        $e = $za.CreateEntry($name); $w = New-Object IO.StreamWriter($e.Open(), $utf8); $w.Write($text); $w.Dispose()
    }
    foreach ($f in 'main.py', 'server.py', 'execution.py', 'nodes.py', 'folder_paths.py') { Add-Entry "ComfyUI-abc/$f" "# $f" }
    Add-Entry 'ComfyUI-abc/comfy/model_base.py' 'class Model: pass'
    Add-Entry 'ComfyUI-abc/../evil.txt' 'evil'
    Add-Entry 'ComfyUI-abc/a/../../evil2.txt' 'evil'
    Add-Entry 'ComfyUI-abc/bad:name.txt' 'reserved'
    Add-Entry 'ComfyUI-abc/CON.txt' 'reserved'
    $za.Dispose(); $zs.Dispose()
    $zipHash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()

    # a scratch pin: the shipped one with this zip's hash
    $pinText = [IO.File]::ReadAllText($pinSrc)
    $realHash = 'a4ec16ad86118ad1609e93d421b0f23230193c57edeb16dfedb327db790c87f1'
    function New-Pin([string]$name, [scriptblock]$edit) {
        $t = $pinText.Replace($realHash, $zipHash)
        if ($edit) { $t = & $edit $t }
        $f = Join-Path $tmp $name; [IO.File]::WriteAllText($f, $t, $utf8); $f
    }
    $pin = New-Pin 'pin.toml'
    $badHashPin = New-Pin 'pin-badhash.toml' { param($t) $t.Replace($zipHash, ('0' * 64)) }
    $evilPin = New-Pin 'pin-evil.toml' { param($t) $t.Replace('"https://github.com/Comfy-Org', '"https://evil.example/Comfy-Org').Replace('archive_hosts = ["github.com", "codeload.github.com"]', 'archive_hosts = ["evil.example"]') }
    $unlistedPin = New-Pin 'pin-unlisted.toml' { param($t) $t.Replace('archive_hosts = ["github.com", "codeload.github.com"]', 'archive_hosts = ["codeload.github.com"]') }

    function Invoke-Script([string[]]$More, [string]$PinFile = $pin, [string]$Root, [string]$Models) {
        if (-not $Root) { $Root = Join-Path $tmp 'root' }
        if (-not $Models) { $Models = Join-Path $tmp 'models' }
        $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script, '-PinFile', $PinFile, '-LockFile', $lock, '-RootOverride', $Root, '-ModelsOverride', $Models,
               '-Uv', $uv, '-ModelRecord', (Join-Path $tmp 'model-downloads.json')) + $More
        $out = Invoke-HiddenText $ps $a
        @{ Out = $out; Code = $LASTEXITCODE }
    }
    function Get-UvLines { if (Test-Path $env:FAKE_UV_LOG) { @(Get-Content $env:FAKE_UV_LOG) } else { @() } }
    $root = Join-Path $tmp 'root'

    # ---- 1. dry run: prints the questions, writes and runs nothing ----
    $r = Invoke-Script @()
    Check 'dry run: exit 0' ($r.Code -eq 0)
    Check 'dry run: says it is a dry run and that nothing is written' ($r.Out -match 'DRY RUN \(nothing is written, downloaded or run')
    Check 'dry run: Q-D1 names the file, github.com and Thicket''s recorded fingerprint' ($r.Out -match 'Q-D1' -and $r.Out -match 'ca3c529cfa8ae81da014258fe34287a02d5279c1\.zip, from github\.com' -and $r.Out -match 'ComfyUI version 0\.37\.0 plus 29 later changes')
    Check 'dry run: Q-D3..Q-D7 name file, source, size' ($r.Out -match 'minimax_h3_fl2va_pruned_int8_convrot\.safetensors, from huggingface\.co \(Comfy-Org/MiniMax-H3, version 4b53a35\)\. Size: 20\.97 GB \(20,970,379,616 bytes\)' -and
        $r.Out -match 'Q-D4' -and $r.Out -match 'qwen3vl_32b_minimax_h3_nvfp4_awq\.safetensors' -and $r.Out -match 'Q-D5' -and $r.Out -match 'Q-D6' -and $r.Out -match 'Q-D7' -and $r.Out -match 'lightx2v/Minimax-h3-Turbo, version ff0edf4\)\. Size: 1\.96 GB \(1,956,193,000 bytes\)')
    Check 'dry run: the one MiniMax H3 licence line is part of each of the five H3 questions, and the old territory text is gone' (([regex]::Matches($r.Out, [regex]::Escape('MiniMax H3 Community License: not open source. Its licence names territory limits; you confirmed you hold permission.'))).Count -eq 5 -and $r.Out -notmatch 'not licensed for use in the European Union')
    Check 'dry run: Q-D0 (the folder lock), Q-D1, then Q-D3..Q-D12 (Q-D2 is the conditional line) are numbered by position, one each' ((@([regex]::Matches($r.Out, '(?m)^Q-D(\d+)  \(run with') | ForEach-Object { [int]$_.Groups[1].Value }) -join ',') -eq '0,1,3,4,5,6,7,8,9,10,11,12' -and $r.Out -notmatch 'Q-\s')
    Check 'dry run: Q-D8..Q-D10 are Wan 2.1 small (file, source, size, folder, licence line)' ($r.Out -match 'Q-D8  \(run with: -Yes wan-2-1-t2v-1-3b-model -Apply\)\s+May On-call download Wan 2\.1 small''s video model \(a small placeholder; it makes video without sound\)\? File: wan2\.1_t2v_1\.3B_fp16\.safetensors, from huggingface\.co \(Comfy-Org/Wan-2\.1, version d625832\)\. Size: 2\.84 GB \(2,838,303,560 bytes\)\. Goes to \S*diffusion_models.*Apache-2\.0: open source\.' -and
        $r.Out -match 'Q-D9  \(run with: -Yes wan-text-reader -Apply\)\s+May On-call download Wan 2\.1 small''s text reader\? File: umt5_xxl_fp8_e4m3fn_scaled\.safetensors, .*Size: 6\.74 GB \(6,735,906,897 bytes\)\..*Apache-2\.0: open source\. \(Wan 2\.2 5B uses the same file\.\)' -and
        $r.Out -match 'Q-D10  \(run with: -Yes wan-2-1-picture-decoder -Apply\)\s+May On-call download Wan 2\.1 small''s picture decoder\? File: wan_2\.1_vae\.safetensors, .*Size: 0\.25 GB \(253,815,318 bytes\)')
    Check 'dry run: Q-D11 and Q-D12 are Wan 2.2 5B (Comfy-Org/Wan-2.2, version 5df3a4a)' ($r.Out -match 'Q-D11  \(run with: -Yes wan-2-2-ti2v-5b-model -Apply\)\s+May On-call download Wan 2\.2 5B''s video model .*Comfy-Org/Wan-2\.2, version 5df3a4a\)\. Size: 10\.00 GB \(9,999,658,848 bytes\)' -and
        $r.Out -match 'Q-D12  \(run with: -Yes wan-2-2-picture-decoder -Apply\)\s+May On-call download Wan 2\.2 5B''s picture decoder\? File: wan2\.2_vae\.safetensors, .*Size: 1\.41 GB \(1,409,400,960 bytes\)\..*\(It also needs the Wan text reader above\.\)')
    Check 'dry run: Q-D2 is listed as conditional' ($r.Out -match 'Q-D2 \(only if the offline probe lists missing parts')
    Check 'dry run: nothing was created under the root, the models folder or the ops log, and uv was never run' (-not (Test-Path $root) -and -not (Test-Path (Join-Path $tmp 'models')) -and -not (Test-Path (Join-Path $tmp 'model-downloads.json')) -and -not (Test-Path $env:FAKE_UV_LOG))
    $r = Invoke-Script @('-Plan')
    Check '-Plan without -Apply is the same dry run' ($r.Code -eq 0 -and $r.Out -match 'DRY RUN' -and -not (Test-Path $root))
    $r = Invoke-Script @('-Plan', '-Apply')
    Check '-Plan -Apply is still a dry run (plan wins): exit 0, nothing written, no uv' ($r.Code -eq 0 -and $r.Out -match 'DRY RUN' -and $r.Out -match 'Plan wins' -and -not (Test-Path $root) -and -not (Test-Path $env:FAKE_UV_LOG))

    # ---- 2. refusals before anything happens ----
    $r = Invoke-Script @('-Yes', 'archive', '-Apply') $evilPin
    Check 'a host outside the script''s own list is refused (even when the pin names it)' ($r.Code -eq 2 -and $r.Out -match 'refused' -and -not (Test-Path $root))
    $oneLinePin = New-Pin 'pin-oneline.toml' { param($t) $x = 'licence = "Apache-2.0: open source."'; if (-not $t.Contains($x)) { throw 'licence line moved' }; $i = $t.IndexOf($x); $t.Substring(0, $i) + 'licence = "Apache-2.0: open source. caf' + [char]0xE9 + '"' + $t.Substring($i + $x.Length) }
    $r = Invoke-Script @() $oneLinePin
    Check 'a licence line with a non-ASCII character is refused before any question is printed' ($r.Code -eq 2 -and $r.Out -match 'not one line of plain text' -and $r.Out -notmatch 'May On-call download')
    $r = Invoke-Script @() $unlistedPin
    Check 'a pin whose archive host list lacks the address''s host is refused' ($r.Code -eq 2)
    $r = Invoke-Script @() $pin 'C:\Users\x\AppData\Local\Hideout\comfyui'
    Check 'a root under AppData is refused' ($r.Code -eq 2 -and $r.Out -match 'outside AppData')
    $r = Invoke-Script @('-Yes', 'bogus', '-Apply')
    Check 'an unknown -Yes is refused' ($r.Code -eq 2 -and $r.Out -match 'not a question')
    $r = Invoke-Script @('-Yes', 'archive', '-Apply') $pin 'C:\Windows\Temp\comfyui-elsewhere'
    Check 'a root that is not the one folder (or a test scratch folder) is refused with the next step, before anything is written' ($r.Code -eq 2 -and $r.Out -match 'works only in C:\\AI\\runtimes\\hideout\\comfyui' -and $r.Out -match 'Next step' -and -not (Test-Path 'C:\Windows\Temp\comfyui-elsewhere'))
    $r = Invoke-Script @('-Yes', 'archive', '-Apply') $pin $root 'C:\Windows\Temp\models-elsewhere'
    Check 'a model folder that is not the shared one (or a scratch folder) is refused' ($r.Code -eq 2 -and $r.Out -match 'works only in C:\\AI\\image-models' -and -not (Test-Path 'C:\Windows\Temp\models-elsewhere'))
    $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script, '-PinFile', $pin, '-LockFile', $lock, '-RootOverride', $root, '-ModelsOverride', (Join-Path $tmp 'models'), '-Uv', $uv, '-ModelRecord', 'C:\Windows\Temp\model-downloads-elsewhere.json')
    $o = Invoke-HiddenText $ps $a
    Check 'a model record that is not the one file (or a scratch file) is refused' ($LASTEXITCODE -eq 2 -and $o -match 'works only in C:\\AI\\config\\model-downloads\.json')
    $movedPin = New-Pin 'pin-moved-root.toml' { param($t) $t.Replace("root = 'C:\AI\runtimes\hideout\comfyui'", "root = 'C:\Windows\Temp\moved'") }
    $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script, '-PinFile', $movedPin, '-LockFile', $lock, '-RootOverride', $root, '-ModelsOverride', (Join-Path $tmp 'models'), '-Uv', $uv)
    $o = Invoke-HiddenText $ps $a
    Check 'a pin whose root is moved by the data is refused even with a scratch override' ($LASTEXITCODE -eq 2 -and $o -match 'the data can''t move the install')
    Check 'those refusals ran no uv and left no root' (-not (Test-Path $env:FAKE_UV_LOG) -and -not (Test-Path (Join-Path $root 'ca3c529cfa8a')))
    $altLock = Join-Path $tmp 'lock-changed.txt'
    [IO.File]::WriteAllText($altLock, ([IO.File]::ReadAllText($lock).Replace('aiohttp==3.14.3', 'aiohttp==3.14.4')), $utf8)
    $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script, '-PinFile', $pin, '-LockFile', $altLock, '-RootOverride', $root, '-ModelsOverride', (Join-Path $tmp 'models'), '-Uv', $uv)
    $o = Invoke-HiddenText $ps $a
    Check 'a lock that is not the one the pin names is refused' ($LASTEXITCODE -eq 2 -and $o -match 'SHA-256 differs')

    # ---- 2b. the test-harness guard (#1855): a real host is refused in test mode, with or without the root confinement ----
    Check 'guard: fake hosts are fake.test, *.fake.test and loopback; nothing else' ((Test-FakeHost 'fake.test') -and (Test-FakeHost 'a.fake.test') -and (Test-FakeHost '127.0.0.1') -and (Test-FakeHost 'localhost') -and (Test-FakeHost '[::1]') -and
        -not (Test-FakeHost 'codeload.github.com') -and -not (Test-FakeHost 'evilfake.test') -and -not (Test-FakeHost 'fake.test.evil.com') -and -not (Test-FakeHost 'huggingface.co'))
    $scratchTopHere = [IO.Path]::GetFullPath($scratchRoot).TrimEnd('\') + '\'
    Check 'guard: a real host is refused whatever the downloader (the plain line names the rule)' ((Get-TestNetworkRefusal 'https://codeload.github.com/Comfy-Org/ComfyUI/zip/x' $scratchTopHere) -match 'not a fake; tests never reach a real host')
    # A copy of the script with its one network call cut off, so these proofs cannot reach a host even if a guard line were broken.
    function New-Mutant([string]$name, [scriptblock]$edit) {
        $d = Join-Path $tmp "$name\tools"; New-Item -ItemType Directory -Force $d | Out-Null
        $t = [IO.File]::ReadAllText($script)
        if (([regex]::Matches($t, [regex]::Escape('$resp = $req.GetResponse()'))).Count -ne 1) { throw 'the network call is no longer one line: update this test' }
        $t = $t.Replace('$resp = $req.GetResponse()', "throw 'BLOCKED-BY-TEST: the network call was reached'")
        if ($edit) { $t = & $edit $t }
        $f = Join-Path $d 'comfyui-install.ps1'; [IO.File]::WriteAllText($f, $t, $utf8); $f
    }
    function Invoke-Mutant([string]$Path, [string[]]$More, [string]$Root) {
        $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $Path, '-PinFile', $pin, '-LockFile', $lock, '-OpsScripts', $here, '-RootOverride', $Root, '-ModelsOverride', (Join-Path $tmp 'mut-plain\target\test-scratch\models-m'),
               '-Uv', $uv, '-ModelRecord', (Join-Path $tmp 'mut-plain\target\test-scratch\model-downloads-m.json')) + $More
        $o = Invoke-HiddenText $ps $a
        @{ Out = $o; Code = $LASTEXITCODE }
    }
    $outside = Join-Path $tmp 'outside-root'   # not under the mutant's own scratch folder
    $m0 = New-Mutant 'mut-plain'
    $r = Invoke-Mutant $m0 @('-Yes', 'archive', '-Apply') $outside
    Check 'guard: the plain script with a root outside scratch is refused by the root rule' ($r.Code -eq 2 -and $r.Out -match 'works only in' -and -not (Test-Path $outside))
    $m1 = New-Mutant 'mut-noconfine' { param($t) $x = 'function Assert-Confined([string]$P, [string]$Allowed, [string]$What, [string]$Flag) {'; if (-not $t.Contains($x)) { throw 'Assert-Confined moved' }; $t.Replace($x, $x + "`r`n    return") }
    $r = Invoke-Mutant $m1 @() $outside
    Check 'guard: the mutation is real: with the root confinement removed a dry run no longer refuses the outside root' ($r.Code -eq 0 -and $r.Out -match 'DRY RUN')
    $r = Invoke-Mutant $m1 @('-Yes', 'archive', '-Apply') $outside
    Check 'guard: confinement removed + a real host: still refused in test mode, one plain line, exit 2, no request made' ($r.Code -eq 2 -and $r.Out -match 'test mode: host github\.com is not a fake; tests never reach a real host' -and $r.Out -notmatch 'BLOCKED-BY-TEST')
    Check 'guard: nothing was downloaded or kept' (@(Get-ChildItem -Recurse -Force -File -ErrorAction SilentlyContinue $outside | Where-Object { $_.Name -like '*.zip*' }).Count -eq 0)
    $m2 = New-Mutant 'mut-noguard' { param($t)
        $rx = '(?s)if \(Test-NetworkTestMode\) \{(\r?\n\s+# Test mode: a fake host served)'
        if (-not [regex]::IsMatch($t, $rx)) { throw 'the Save-Download guard moved' }
        $y = $t.Replace('function Assert-Confined([string]$P, [string]$Allowed, [string]$What, [string]$Flag) {', 'function Assert-Confined([string]$P, [string]$Allowed, [string]$What, [string]$Flag) {' + "`r`n    return")
        [regex]::Replace($y, $rx, 'if ($false) {$1') }
    $r = Invoke-Mutant $m2 @('-Yes', 'archive', '-Apply') $outside
    Check 'guard: confinement AND the download guard removed: the connection wall still refuses (the cut-off network call is not reached)' ($r.Code -eq 2 -and $r.Out -match 'test mode never opens a connection' -and $r.Out -notmatch 'BLOCKED-BY-TEST')
    # a fake host with a fake downloader: the file arrives without a connection, and is still checked against the pin
    $fakeDl = Join-Path $tmp 'fake-downloader.ps1'
    [IO.File]::WriteAllText($fakeDl, "param([string]`$Url, [string]`$Part)`r`nAdd-Content -LiteralPath `$env:FAKE_DL_LOG -Value `$Url`r`nCopy-Item -LiteralPath `$env:FAKE_DL_ZIP -Destination `$Part -Force`r`n", $utf8)
    $env:FAKE_DL_LOG = Join-Path $tmp 'fake-dl.log'; $env:FAKE_DL_ZIP = $zip
    $fakePin = New-Pin 'pin-fake-host.toml' { param($t) $t.Replace('"https://github.com/Comfy-Org', '"https://fake.test/Comfy-Org').Replace('archive_hosts = ["github.com", "codeload.github.com"]', 'archive_hosts = ["fake.test"]') }
    $fakeBad = New-Pin 'pin-fake-badhash.toml' { param($t) $t.Replace('"https://github.com/Comfy-Org', '"https://fake.test/Comfy-Org').Replace('archive_hosts = ["github.com", "codeload.github.com"]', 'archive_hosts = ["fake.test"]').Replace($zipHash, ('0' * 64)) }
    $r = Invoke-Script @('-Yes', 'archive', '-Apply') $fakeBad (Join-Path $tmp 'root-fake')
    Check 'guard: a fake host but no fake downloader: refused, nothing sent' ($r.Code -eq 2 -and $r.Out -match 'no fake downloader')
    $env:FOXGLOVE_TEST_DOWNLOADER = $fakeDl
    $r = Invoke-Script @('-Yes', 'archive', '-Apply') $fakeBad (Join-Path $tmp 'root-fake')
    Check 'guard: a fake host with a fake downloader: it delivered the file (no connection) and the hash check still ran' ($r.Code -eq 4 -and $r.Out -match 'SHA-256 mismatch' -and (Test-Path $env:FAKE_DL_LOG) -and (Get-Content -Raw $env:FAKE_DL_LOG) -match 'https://fake\.test/')
    $r = Invoke-Mutant $m0 @('-Yes', 'archive', '-Apply') (Join-Path $tmp 'mut-plain\target\test-scratch\root-fake2')
    Check 'guard: a real host is refused even with a fake downloader set' ($r.Code -eq 2 -and $r.Out -match 'not a fake' -and $r.Out -notmatch 'BLOCKED-BY-TEST' -and -not (Test-Path (Join-Path $tmp 'mut-plain\target\test-scratch\root-fake2\_download\ca3c529cfa8ae81da014258fe34287a02d5279c1.zip.part')))
    # a downloader that is not a rooted .ps1 file under scratch with no link on the way is refused: outside scratch, a bare command name, a relative path, another extension, a junction
    $outDl = Join-Path $repo 'target\evil-downloader.ps1'   # outside target\test-scratch; never created
    $txtDl = Join-Path $tmp 'dl.txt'; Set-Content $txtDl 'x'
    $realDir = Join-Path $tmp 'dl-real'; New-Item -ItemType Directory $realDir | Out-Null; Copy-Item $fakeDl (Join-Path $realDir 'dl.ps1')
    $null = New-Item -ItemType Junction -Path (Join-Path $tmp 'dl-link') -Target $realDir
    $n = 0
    foreach ($bad in $outDl, 'powershell', 'fake-downloader.ps1', '.\fake-downloader.ps1', $txtDl, (Join-Path $tmp 'dl-link\dl.ps1'), (Join-Path $tmp 'nope.ps1'), (Join-Path $tmp 'dl-real\..\..\evil.ps1')) {
        $env:FOXGLOVE_TEST_DOWNLOADER = $bad; $n++
        $r = Invoke-Script @('-Yes', 'archive', '-Apply') $fakeBad (Join-Path $tmp "root-fake3-$n")
        Check "guard: downloader '$([IO.Path]::GetFileName($bad))' is refused ($n)" ($r.Code -eq 2 -and $r.Out -match 'no fake downloader under the test')
    }
    [IO.Directory]::Delete((Join-Path $tmp 'dl-link'))
    Remove-Item Env:FOXGLOVE_TEST_DOWNLOADER
    $env:FOXGLOVE_TEST_DOWNLOADER = (Join-Path $realDir 'dl.ps1')
    $r = Invoke-Script @('-Yes', 'archive', '-Apply') $fakeBad (Join-Path $tmp 'root-fake4')
    Check 'guard: the same file straight under scratch (no link) is served' ($r.Code -eq 4 -and $r.Out -match 'SHA-256 mismatch')
    Remove-Item Env:FOXGLOVE_TEST_DOWNLOADER
    # a pin that names a.fake.test is accepted by the script's own list and the guard alike
    $subPin = New-Pin 'pin-sub-fake.toml' { param($t) $t.Replace('"https://github.com/Comfy-Org', '"https://a.fake.test/Comfy-Org').Replace('archive_hosts = ["github.com", "codeload.github.com"]', 'archive_hosts = ["a.fake.test"]').Replace($zipHash, ('0' * 64)) }
    $env:FOXGLOVE_TEST_DOWNLOADER = $fakeDl
    $r = Invoke-Script @('-Yes', 'archive', '-Apply') $subPin (Join-Path $tmp 'root-fake5')
    Check 'guard: a.fake.test is on both lists (served, then the hash check runs)' ($r.Code -eq 4 -and $r.Out -match 'SHA-256 mismatch')
    Remove-Item Env:FOXGLOVE_TEST_DOWNLOADER
    Check 'guard: [::1] through [Uri] is loopback, 2130706433 and 127.1 too, ::ffff:8.8.8.8 and 8.8.8.8 are not' ((Test-FakeHost ([Uri]'https://[::1]/').Host) -and (Test-FakeHost ([Uri]'http://2130706433/').Host) -and (Test-FakeHost ([Uri]'http://127.1/').Host) -and -not (Test-FakeHost ([Uri]'http://[::ffff:8.8.8.8]/').Host) -and -not (Test-FakeHost '8.8.8.8'))
    Check 'guard: any non-empty FOXGLOVE_TEST_MODE is test mode (fail closed); empty is not' (((@('1', 'true', 'yes', ' 1', '0') | ForEach-Object { $env:FOXGLOVE_TEST_MODE = $_; Test-NetworkTestMode }) -notcontains $false) -and (& { $env:FOXGLOVE_TEST_MODE = ''; -not (Test-NetworkTestMode) }))
    $env:FOXGLOVE_TEST_MODE = '1'

    # ---- 2c. default deny: the test-only parameters are refused when test mode is off (nothing read, written or sent) ----
    function Invoke-NoMode([string[]]$More) {
        $saved = $env:FOXGLOVE_TEST_MODE; Remove-Item Env:FOXGLOVE_TEST_MODE
        try { $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script) + $More; $o = Invoke-HiddenText $ps $a; @{ Out = $o; Code = $LASTEXITCODE } }
        finally { $env:FOXGLOVE_TEST_MODE = $saved }
    }
    $dd = Join-Path $tmp 'deny-root'
    $r = Invoke-NoMode @()
    Check 'default deny: without overrides and without test mode the script still runs (a dry run, nothing sent)' ($r.Code -eq 0 -and $r.Out -match 'DRY RUN')
    foreach ($case in @(@('-RootOverride', $dd), @('-ModelsOverride', (Join-Path $tmp 'deny-models')), @('-Uv', $uv), @('-ArchiveFile', $zip), @('-OpsScripts', $here), @('-PinFile', $pin), @('-LockFile', $lock), @('-ModelRecord', (Join-Path $tmp 'deny-record.json')))) {
        $r = Invoke-NoMode $case
        Check "default deny: $($case[0]) without test mode is refused (exit 2, one plain line, nothing created)" ($r.Code -eq 2 -and $r.Out -match 'exist only for tests' -and $r.Out -match [regex]::Escape($case[0].TrimStart('-')) -and -not (Test-Path $dd) -and -not (Test-Path (Join-Path $tmp 'deny-models')) -and -not (Test-Path (Join-Path $tmp 'deny-record.json')))
    }
    $r = Invoke-NoMode @('-RootOverride', 'C:\Windows\Temp\comfyui-elsewhere', '-Yes', 'archive')
    Check 'default deny: the incident shape (an outside root, no test mode) is refused by the parameter rule and made nothing' ($r.Code -eq 2 -and $r.Out -match 'exist only for tests' -and -not (Test-Path 'C:\Windows\Temp\comfyui-elsewhere'))
    $r = Invoke-NoMode @('-ModelRecord', 'C:\AI\config\model-downloads.json')
    Check 'default deny: the default model record, named, is not a test-only use' ($r.Code -eq 0)

    $r = Invoke-Mutant $m0 @('-Yes', 'archive', '-Apply', '-ArchiveFile', $zip) (Join-Path $tmp 'mut-plain\target\test-scratch\root-uv')
    Check 'guard: a uv outside the mutant''s scratch folder is refused in test mode (a real uv could reach pypi)' ($r.Code -eq 2 -and $r.Out -match 'only a fake uv')


    # ---- 3. a wrong archive hash keeps nothing ----
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-ArchiveFile', $zip) $badHashPin
    Check 'a wrong archive hash: exit 4, mismatch said' ($r.Code -eq 4 -and $r.Out -match 'SHA-256 mismatch')
    Check 'a wrong archive hash: nothing unpacked, no .part, no archive kept, no uv' (-not (Test-Path (Join-Path $root 'ca3c529cfa8a\app')) -and -not (Test-Path (Join-Path $root 'ca3c529cfa8a\app.new')) -and
        -not (Test-Path (Join-Path $root '_download\ca3c529cfa8ae81da014258fe34287a02d5279c1.zip')) -and -not (Test-Path (Join-Path $root '_download\ca3c529cfa8ae81da014258fe34287a02d5279c1.zip.part')) -and -not (Test-Path $env:FAKE_UV_LOG))

    # ---- 4. a good install from the local archive ----
    $dir = Join-Path $root 'ca3c529cfa8a'; $app = Join-Path $dir 'app'
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-ArchiveFile', $zip)
    Check 'install: exit 0' ($r.Code -eq 0)
    if ($r.Code -ne 0) { Write-Host $r.Out }
    Check 'install: the app is unpacked without the top folder' ((Test-Path (Join-Path $app 'main.py')) -and (Test-Path (Join-Path $app 'comfy\model_base.py')))
    Check 'install: the zip-slip entries and reserved names were skipped, nothing escaped' (-not (Test-Path (Join-Path $dir 'evil.txt')) -and -not (Test-Path (Join-Path $root 'evil.txt')) -and -not (Test-Path (Join-Path $tmp 'evil.txt')) -and -not (Test-Path (Join-Path $dir 'evil2.txt')) -and
        -not (Test-Path (Join-Path $app 'evil.txt')) -and -not (Test-Path (Join-Path $app 'evil2.txt')) -and -not (Test-Path (Join-Path $app 'CON.txt')) -and (@(Get-ChildItem -Recurse -Force $app | Where-Object { $_.Name -like '*bad*' }).Count -eq 0))
    Check 'install: the environment, model paths, work folders and record are there' ((Test-Path (Join-Path $app '.venv\Scripts\python.exe')) -and (Test-Path (Join-Path $dir 'extra_model_paths.yaml')) -and (Test-Path (Join-Path $root 'work\output')) -and (Test-Path (Join-Path $root 'work\custom_nodes')) -and (Test-Path (Join-Path $dir 'install.json')))
    $yaml = Get-Content -Raw (Join-Path $dir 'extra_model_paths.yaml')
    Check 'install: extra_model_paths.yaml names the shared model folder' ($yaml -match 'base_path: ' -and $yaml -match 'diffusion_models: diffusion_models' -and $yaml -match 'loras: loras')
    $rec = Get-Content -Raw (Join-Path $dir 'install.json') | ConvertFrom-Json
    $mainHash = (Get-FileHash -Algorithm SHA256 (Join-Path $app 'main.py')).Hash.ToLowerInvariant()
    Check 'install: install.json names the pin, the interpreter and each file with size, time and hash' ($rec.commit -eq 'ca3c529cfa8ae81da014258fe34287a02d5279c1' -and $rec.folder -eq 'ca3c529cfa8a' -and $rec.version -eq 1 -and $rec.python.size -eq 16 -and $rec.python.version -eq '3.12.10' -and $rec.uv -eq '0.12.15' -and
        $rec.files.'app/main.py'.sha256 -eq $mainHash -and $rec.files.'app/main.py'.size -gt 0 -and $rec.files.'app/main.py'.mtime -gt 1e12 -and $null -ne $rec.files.'app/.venv/Scripts/python.exe' -and $null -ne $rec.files.'app/.venv/pyvenv.cfg' -and $null -ne $rec.files.'app/comfy/model_base.py')
    $raw = [IO.File]::ReadAllBytes((Join-Path $dir 'install.json'))
    Check 'install: install.json has no byte-order mark (the app reads it strictly)' ($raw[0] -eq 123)
    $uvl = Get-UvLines
    $pipLines = @($uvl | Where-Object { $_ -like 'pip install*' })
    Check 'uv: every pip install line has --require-hashes, this run''s was offline, and the torch index is the pinned one' ($pipLines.Count -ge 1 -and @($pipLines | Where-Object { $_ -notmatch '--require-hashes' }).Count -eq 0 -and @($pipLines | Where-Object { $_ -notmatch '--offline' }).Count -eq 0 -and @($pipLines | Where-Object { $_ -match '--extra-index-url https://download\.pytorch\.org/whl/cu130 --index-strategy unsafe-best-match' }).Count -eq $pipLines.Count)
    Check 'uv: Python is looked for and never downloaded' (@($uvl | Where-Object { $_ -match '^python find --system 3\.12 --no-python-downloads$' }).Count -eq 1 -and @($uvl | Where-Object { $_ -match '^venv ' -and $_ -notmatch '--no-python-downloads' }).Count -eq 0)
    Check 'install: the log has no URL query or secret (host and names only)' ($true -and (Test-Path (Join-Path $root 'comfyui-install.log')) -and -not ((Get-Content -Raw (Join-Path $root 'comfyui-install.log')) -match '\?|token|Signature|Authorization'))
    Check 'install: Thicket''s copy was never named' (-not ((Get-Content -Raw (Join-Path $root 'comfyui-install.log')) -match 'AI\\runtimes\\comfyui\b'))

    # ---- 5. the same again: nothing is overwritten ----
    $before = (Get-FileHash (Join-Path $dir 'install.json')).Hash
    Clear-Content $env:FAKE_UV_LOG
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-ArchiveFile', $zip)
    Check 'a second -Yes archive without -Reinstall changes nothing and runs no uv' ($r.Code -eq 0 -and $r.Out -match 'already installed' -and (Get-FileHash (Join-Path $dir 'install.json')).Hash -eq $before -and @(Get-UvLines).Count -eq 0)

    # ---- 6. -Reinstall keeps what the maker wrote ----
    foreach ($k in 'user', 'input', 'output', 'temp') { New-Item -ItemType Directory -Force (Join-Path $app $k) | Out-Null; Set-Content (Join-Path $app "$k\keep.txt") "kept $k" }
    Set-Content (Join-Path $app '.venv\keep.txt') 'kept venv'
    Set-Content (Join-Path $app 'main.py') '# changed by hand'
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-Reinstall', '-ArchiveFile', $zip)
    Check 'reinstall: exit 0, main.py is the archive''s again' ($r.Code -eq 0 -and (Get-Content -Raw (Join-Path $app 'main.py')) -match '^# main\.py')
    Check 'reinstall: .venv, user, input, output and temp survive' ((Test-Path (Join-Path $app '.venv\keep.txt')) -and (Test-Path (Join-Path $app 'user\keep.txt')) -and (Test-Path (Join-Path $app 'input\keep.txt')) -and (Test-Path (Join-Path $app 'output\keep.txt')) -and (Test-Path (Join-Path $app 'temp\keep.txt')))
    $rec2 = Get-Content -Raw (Join-Path $dir 'install.json') | ConvertFrom-Json
    Check 'reinstall: the record does not list files in the maker''s own folders' (@($rec2.files.PSObject.Properties.Name | Where-Object { $_ -match '/(user|input|output|temp)/' -or ($_ -match '/\.venv/' -and $_ -ne 'app/.venv/Scripts/python.exe' -and $_ -ne 'app/.venv/pyvenv.cfg') }).Count -eq 0)

    # ---- 6b. an unfinished swap and a planted link are refused, never deleted through ----
    $kept = Join-Path $dir '_kept'
    New-Item -ItemType Directory -Force (Join-Path $kept 'user') | Out-Null
    Set-Content (Join-Path $kept 'user\mine.txt') 'my data'
    $mainBefore = Get-Content -Raw (Join-Path $app 'main.py')
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-Reinstall', '-ArchiveFile', $zip)
    Check 'an earlier swap that did not finish (_kept exists): refused with the next step, _kept and the app untouched' ($r.Code -eq 2 -and $r.Out -match 'earlier swap did not finish' -and $r.Out -match 'Next step' -and (Get-Content -Raw (Join-Path $kept 'user\mine.txt')).Trim() -eq 'my data' -and (Get-Content -Raw (Join-Path $app 'main.py')) -eq $mainBefore)
    Remove-Item -LiteralPath $kept -Recurse -Force
    $canaryDir = Join-Path $tmp 'canary-target'
    New-Item -ItemType Directory -Force $canaryDir | Out-Null
    Set-Content (Join-Path $canaryDir 'canary.txt') 'must survive'
    $null = New-Item -ItemType Junction -Path (Join-Path $dir 'app.new') -Target $canaryDir
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-Reinstall', '-ArchiveFile', $zip)
    Check 'a junction planted at app.new is refused and the delete never goes through it' ($r.Code -eq 2 -and $r.Out -match 'link or junction' -and (Test-Path (Join-Path $canaryDir 'canary.txt')))
    [IO.Directory]::Delete((Join-Path $dir 'app.new'))
    Check 'the planted junction was removed without touching its target' ((Test-Path (Join-Path $canaryDir 'canary.txt')) -and -not (Test-Path (Join-Path $dir 'app.new')))
    $null = New-Item -ItemType Junction -Path (Join-Path $app 'planted') -Target $canaryDir
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-Reinstall', '-ArchiveFile', $zip)
    Check 'a junction inside the app folder is refused before anything is moved (the app and its kept folders stay)' ($r.Code -eq 2 -and $r.Out -match 'link or junction' -and (Test-Path (Join-Path $canaryDir 'canary.txt')) -and -not (Test-Path (Join-Path $dir '_kept')) -and (Test-Path (Join-Path $app 'user\keep.txt')))
    [IO.Directory]::Delete((Join-Path $app 'planted'))

    # ---- 7. wheels: the one run without --offline; the probe; a cache that lacks parts ----
    Clear-Content $env:FAKE_UV_LOG
    $r = Invoke-Script @('-Yes', 'wheels', '-Apply')
    $pl = @(Get-UvLines | Where-Object { $_ -like 'pip install*' })
    Check '-Yes wheels: the pip install line has --require-hashes, --only-binary :all: and no --offline' ($r.Code -eq 0 -and $pl.Count -eq 1 -and $pl[0] -match '--require-hashes' -and $pl[0] -match '--only-binary :all:' -and $pl[0] -notmatch '--offline')
    Clear-Content $env:FAKE_UV_LOG
    $env:FAKE_UV_PIP_CODE = '1'
    $r = Invoke-Script @('-Probe', '-Apply')
    Check '-Probe: offline, dry-run, hash-locked, says which parts are missing, removes its scratch folder' ($r.Code -eq 0 -and $r.Out -match 'the cache lacks parts' -and $r.Out -match 'aiohttp==3\.14\.3' -and (Get-UvLines | Where-Object { $_ -like 'pip install*' } | Where-Object { $_ -match '--offline' -and $_ -match '--dry-run' -and $_ -match '--require-hashes' }).Count -eq 1 -and -not (Test-Path (Join-Path $root '_plan')))
    Clear-Content $env:FAKE_UV_LOG
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-Reinstall', '-ArchiveFile', $zip)
    Check 'an offline install that the cache cannot finish stops with exit 5 and says Q-D2 is needed' ($r.Code -eq 5 -and $r.Out -match 'needs Q-D2')
    $env:FAKE_UV_PIP_CODE = '0'

    # ---- 8. never overwrites another version, or a different model file ----
    $other = Join-Path $tmp 'root-other'
    $od = Join-Path $other 'ca3c529cfa8a'; New-Item -ItemType Directory -Force $od | Out-Null
    $otherRec = '{"version":1,"commit":"1111111111111111111111111111111111111111","folder":"111111111111","installed":"x","uv":"0","python":{"path":"p","size":1,"version":"3"},"files":{}}'
    [IO.File]::WriteAllText((Join-Path $od 'install.json'), $otherRec, $utf8)
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-ArchiveFile', $zip) $pin $other
    Check 'another version in the folder is refused and left as it was' ($r.Code -eq 2 -and $r.Out -match 'never overwrites' -and (Get-Content -Raw (Join-Path $od 'install.json')) -eq $otherRec -and -not (Test-Path (Join-Path $od 'app')))
    $models = Join-Path $tmp 'models'
    New-Item -ItemType Directory -Force (Join-Path $models 'vae') | Out-Null
    Set-Content (Join-Path $models 'vae\minimax_h3_audio_vae_fp32.safetensors') 'some other file'
    $r = Invoke-Script @('-Yes', 'minimax-h3-sound-decoder', '-Apply')
    Check 'a model file that exists and differs is never overwritten (refused before any connection)' ($r.Code -eq 2 -and $r.Out -match 'never overwritten' -and (Get-Content -Raw (Join-Path $models 'vae\minimax_h3_audio_vae_fp32.safetensors')).Trim() -eq 'some other file' -and -not (Test-Path (Join-Path $models 'vae\minimax_h3_audio_vae_fp32.safetensors.part')))

    # the Wan files have the same protections as the H3 five (one code path, by id)
    New-Item -ItemType Directory -Force (Join-Path $models 'text_encoders') | Out-Null
    Set-Content (Join-Path $models 'text_encoders\umt5_xxl_fp8_e4m3fn_scaled.safetensors') 'my own copy'
    $r = Invoke-Script @('-Yes', 'wan-text-reader', '-Apply')
    Check 'a Wan file that exists and differs is never overwritten (refused before any connection)' ($r.Code -eq 2 -and $r.Out -match 'never overwritten' -and (Get-Content -Raw (Join-Path $models 'text_encoders\umt5_xxl_fp8_e4m3fn_scaled.safetensors')).Trim() -eq 'my own copy' -and -not (Test-Path (Join-Path $models 'text_encoders\umt5_xxl_fp8_e4m3fn_scaled.safetensors.part')))
    $r = Invoke-Script @('-Yes', 'wan-2-2-ti2v-5b-model', '-Apply')
    Check 'a Wan download in test mode never reaches huggingface.co: refused, nothing sent, no partial file' ($r.Code -eq 2 -and $r.Out -match 'tests never reach a real host' -and -not (Test-Path (Join-Path $models 'diffusion_models\wan2.2_ti2v_5B_fp16.safetensors.part')) -and -not (Test-Path (Join-Path $models 'diffusion_models\wan2.2_ti2v_5B_fp16.safetensors')))
    $gatedPin = New-Pin 'pin-gated.toml' { param($t) $t.Replace('id = "wan-2-1-picture-decoder"', ('id = "wan-2-1-picture-decoder"' + "`ngated = true")) }
    $r = Invoke-Script @() $gatedPin
    Check 'a download marked gated (wants a sign-in) is refused' ($r.Code -eq 2 -and $r.Out -match 'wants a sign-in')
    $strayPin = New-Pin 'pin-stray-model.toml' { param($t) $t.Replace('files = ["wan-2-1-t2v-1-3b-model", "wan-text-reader", "wan-2-1-picture-decoder"]', 'files = ["wan-2-1-t2v-1-3b-model", "wan-text-reader", "not-a-download"]') }
    $r = Invoke-Script @() $strayPin
    Check 'a video model that names a file the pin does not list is refused' ($r.Code -eq 2 -and $r.Out -match 'not a download in the pin')
    $codeText = [IO.File]::ReadAllText($script)
    Check 'script: no video model or model file is named in the code (the pin data is the only place)' ($codeText -notmatch '(?i)wan2|wan-2|wan_2|minimax_h3|\bh3\b|umt5')

    # ---- 8b. the folder lock: a system security change, print only under test ----
    $r = Invoke-Script @('-Plan')
    Check 'the plan puts the folder lock first, as a system security change that needs the typed yes' ($r.Code -eq 0 -and $r.Out -match 'Q-D0' -and $r.Out -match 'SYSTEM SECURITY CHANGE' -and $r.Out -match 'typed yes' -and $r.Out -match 'Authenticated Users' -and $r.Out -match 'REFUSES, changing nothing' -and $r.Out -match '-Yes lock -Apply')
    $r = Invoke-Script @('-Yes', 'lock', '-Apply') $pin (Join-Path $tmp 'root-lock')
    Check 'the lock under test prints what it would change and changes nothing' ($r.Code -eq 0 -and $r.Out -match 'lock: this will first check every folder from the drive root down' -and $r.Out -match 'turn off inheritance' -and $r.Out -match 'Full control to only' -and $r.Out -match 'print only' -and $r.Out -notmatch 'lock: done')
    # the whole path: fake chains (FOXGLOVE_TEST_CHAIN, test mode only), print-only, no access list is read or changed
    function New-Chain([string]$name, $parts) {
        $f = Join-Path $tmp $name
        [IO.File]::WriteAllText($f, (ConvertTo-Json -InputObject @($parts) -Depth 5), $utf8)
        $f
    }
    function New-Part([string]$path, [bool]$reparse = $false, [bool]$ownerOk = $true, $others = @()) {
        @{ Path = $path; Exists = $true; Reparse = $reparse; Owner = $(if ($ownerOk) { 'FURY\fuchs' } else { 'FURY\sandbox' }); OwnerTrusted = $ownerOk; Others = @($others) }
    }
    $modifyMask = 1245631   # Modify: includes Delete (65536)
    $readMask = 1179817     # Read and execute
    $sandbox = @{ Name = 'FURY\CodexSandboxUsers'; Mask = $modifyMask }
    $reader = @{ Name = 'BUILTIN\Users'; Mask = $readMask }
    $good = @((New-Part 'C:\'), (New-Part 'C:\Users'), (New-Part 'C:\Users\u\ai-runtimes' $false $true @($reader)), (New-Part 'C:\Users\u\ai-runtimes\comfyui'))
    $env:FOXGLOVE_TEST_CHAIN = New-Chain 'chain-good.json' $good
    $r = Invoke-Script @('-Yes', 'lock', '-Apply') $pin (Join-Path $tmp 'root-chain-good')
    Check 'a chain nobody else can delete through: the plan says the whole path is safe and stays print-only' ($r.Code -eq 0 -and $r.Out -match 'whole path is safe' -and $r.Out -match 'print only' -and $r.Out -notmatch 'lock: done')
    $deletable = @((New-Part 'C:\'), (New-Part 'C:\AI' $false $true @($sandbox)), (New-Part 'C:\AI\runtimes' $false $true @($sandbox)), (New-Part 'C:\AI\runtimes\hideout' $false $true @($sandbox)), (New-Part 'C:\AI\runtimes\hideout\comfyui'))
    $env:FOXGLOVE_TEST_CHAIN = New-Chain 'chain-deletable.json' $deletable
    $r = Invoke-Script @('-Yes', 'lock', '-Apply') $pin (Join-Path $tmp 'root-chain-del')
    Check 'an ancestor another account can delete or rename is refused (exit 2) before anything changes, naming each folder and where to move the root' ($r.Code -eq 2 -and $r.Out -match 'C:\\AI lets FURY\\CodexSandboxUsers delete, rename or re-permission it' -and $r.Out -match 'C:\\AI\\runtimes\\hideout lets' -and $r.Out -match 'above' -and $r.Out -match 'ai-runtimes\\comfyui' -and $r.Out -notmatch 'lock: done' -and $r.Out -notmatch 'whole path is safe')
    $junction = @((New-Part 'C:\'), (New-Part 'C:\AI' $true), (New-Part 'C:\AI\runtimes'), (New-Part 'C:\AI\runtimes\hideout'), (New-Part 'C:\AI\runtimes\hideout\comfyui'))
    $env:FOXGLOVE_TEST_CHAIN = New-Chain 'chain-junction.json' $junction
    $r = Invoke-Script @('-Yes', 'lock', '-Apply') $pin (Join-Path $tmp 'root-chain-junction')
    Check 'a junction or link anywhere on the path is refused (exit 2)' ($r.Code -eq 2 -and $r.Out -match 'C:\\AI is a junction or link' -and $r.Out -match 'ai-runtimes\\comfyui' -and $r.Out -notmatch 'whole path is safe')
    $foreign = @((New-Part 'C:\'), (New-Part 'C:\AI'), (New-Part 'C:\AI\runtimes' $false $false), (New-Part 'C:\AI\runtimes\hideout'), (New-Part 'C:\AI\runtimes\hideout\comfyui'))
    $env:FOXGLOVE_TEST_CHAIN = New-Chain 'chain-foreign.json' $foreign
    $r = Invoke-Script @('-Yes', 'lock', '-Apply') $pin (Join-Path $tmp 'root-chain-foreign')
    Check 'a folder owned by another account is refused (exit 2)' ($r.Code -eq 2 -and $r.Out -match 'C:\\AI\\runtimes is owned by FURY\\sandbox' -and $r.Out -notmatch 'whole path is safe')
    $leafLink = @((New-Part 'C:\'), (New-Part 'C:\Users\u\ai-runtimes'), (New-Part 'C:\Users\u\ai-runtimes\comfyui' $true))
    $env:FOXGLOVE_TEST_CHAIN = New-Chain 'chain-leaf-link.json' $leafLink
    $r = Invoke-Script @('-Yes', 'lock', '-Apply') $pin (Join-Path $tmp 'root-chain-leaf')
    Check 'the install root itself being a link is refused (exit 2)' ($r.Code -eq 2 -and $r.Out -match 'comfyui is a junction or link')
    Remove-Item Env:FOXGLOVE_TEST_CHAIN -ErrorAction SilentlyContinue
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-ArchiveFile', $zip) $pin (Join-Path $tmp 'root-chain-archive')
    Check 'the chain file is read only under test mode, and an install in test mode is not blocked by the lock' ($r.Code -ne 2 -or $r.Out -notmatch 'junction|owned by')
    $lockText = [IO.File]::ReadAllText($script)
    Check 'script: no icacls call, and Set-Acl appears once, after the test-mode return in Lock-Root' ($lockText -notmatch '(?i)icacls' -and ([regex]::Matches($lockText, 'Set-Acl')).Count -eq 1 -and $lockText -notmatch 'SetAccessControl|icacls' -and $lockText.IndexOf('print only: no access list') -lt $lockText.IndexOf('Set-Acl'))
    Check 'script: the archive and environment steps refuse until the root is locked' (([regex]::Matches($lockText, 'Assert-RootLocked')).Count -ge 3)

    # ---- 9. held while a game runs ----
    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\Program Files (x86)\Steam\steamapps\common\Game\game.exe'
    $r = Invoke-Script @('-Yes', 'archive', '-Apply', '-ArchiveFile', $zip) $pin (Join-Path $tmp 'root-game')
    Check 'a running game holds the install (exit 3) and nothing is written' ($r.Code -eq 3 -and -not (Test-Path (Join-Path $tmp 'root-game')))
    $env:FOXGLOVE_OPS_GAME_PATHS = 'C:\x\y.exe'

    # ---- 10. the script's own text ----
    $text = [IO.File]::ReadAllText($script)
    Check 'script: --require-hashes is in the uv install and probe lines, never turned off' (([regex]::Matches($text, "'--require-hashes'")).Count -ge 2 -and $text -notmatch 'no-require-hashes' -and $text -notmatch '--no-verify|--trusted-host|--allow-insecure|--no-binary|--index-url')
    Check 'script: --only-binary :all: is on the uv install and probe lines (no build step, so no unhashed build requirement)' (([regex]::Matches($text, "'--only-binary', ':all:'")).Count -ge 2)
    Check 'script: the archive is hashed after it has been moved to the file that is unpacked' ($text -match 'Get-Sha256 \$zip' -and $text -notmatch 'Get-Sha256 \$part\s*\r?\n\s*if \(\$got -ne \$p\.archive_sha256')
    $launcher = 'Start-' + 'Process'   # spelled in two parts so the console lint does not read this line as a launch
    Check 'script: no process launcher of its own, no shell line' ($text -notmatch ('(?i)' + $launcher) -and $text -notmatch '(?i)\bcmd(\.exe)?"?\s+/c\b')
    Check 'script: the Thicket copy''s path appears in comments only' (@($text -split "`n" | Where-Object { -not $_.TrimStart().StartsWith('#') -and $_ -match 'AI\\runtimes\\comfyui([^\\]|$)' }).Count -eq 0)
    Check 'script: ASCII only (PowerShell 5.1 reads it without a byte-order mark)' (-not ($text -match '[^\x00-\x7F]'))
} finally {
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
    Remove-Item Env:FOXGLOVE_TEST_MODE, Env:FOXGLOVE_TEST_DOWNLOADER, Env:FAKE_DL_LOG, Env:FAKE_DL_ZIP, Env:FAKE_UV_LOG, Env:FAKE_UV_PY, Env:FAKE_UV_PIP_CODE, Env:FOXGLOVE_OPS_DIR, Env:FOXGLOVE_OPS_GAME_PATHS, Env:FOXGLOVE_OPS_GPU_UTIL -ErrorAction SilentlyContinue
}
if ($fails) { Write-Host "$fails comfyui-install test(s) FAILED"; exit 1 }
Write-Host 'comfyui-install tests passed'
exit 0
