# MIT. Window-free tests for scripts/ops/deploy-hideout.ps1 and rollback-hideout.ps1: a temp folder, fake exes (bytes
# with the build marker) and a scratch HKCU subkey that is deleted at the end. They NEVER touch the real
# HKCU\Software\Hideout (read before and after, to prove it), %LOCALAPPDATA%\Programs\Hideout or the real Start menu.
#   powershell -File scripts\ops\test-deploy-hideout.ps1
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
. (Join-Path $here 'ops-common.ps1')   # Invoke-HiddenText: every child below runs with no console window
$fails = 0
function Check([string]$name, $cond) { if ($cond) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:fails++ } }
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("deploy-hideout-test-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $tmp | Out-Null
$ps = (Get-Command powershell).Source
$deploy = Join-Path $here 'deploy-hideout.ps1'
$back = Join-Path $here 'rollback-hideout.ps1'
$root = Join-Path $tmp 'Programs\Hideout'
$menu = Join-Path $tmp 'StartMenu'
$startup = Join-Path $tmp 'Startup'
$regRoot = 'HKCU:\Software\HideoutDeployTest-' + [guid]::NewGuid().ToString('N')
$key = "$regRoot\Installer"
$real = 'HKCU:\Software\Hideout\Installer'
function Snap-Real { if (Test-Path $real) { (Get-ItemProperty $real | Out-String) } else { 'absent' } }
$realBefore = Snap-Real
function Deploy { Invoke-HiddenText $ps (@('-NoProfile', '-File', $deploy, '-Root', $root, '-RegistryRoot', $regRoot, '-StartMenuDir', $menu) + $args) }
function Back { Invoke-HiddenText $ps (@('-NoProfile', '-File', $back, '-Root', $root, '-RegistryRoot', $regRoot, '-StartMenuDir', $menu, '-StartupDir', $startup) + $args) }
function New-FakeExe([string]$path, [string]$text, [string]$mark = 'hideout-build: lab-switches=off') {
    [IO.File]::WriteAllBytes($path, [Text.Encoding]::ASCII.GetBytes("MZ fake $text`n$mark`n"))
}
function Text-Of([string]$path) { [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($path)) }
function Prev-Count { if (Test-Path "$root\previous") { @(Get-ChildItem "$root\previous" -Directory).Count } else { 0 } }
try {
    $v1 = Join-Path $tmp 'v1.exe'; New-FakeExe $v1 'one'
    $v2 = Join-Path $tmp 'v2.exe'; New-FakeExe $v2 'two'
    $v3 = Join-Path $tmp 'v3.exe'; New-FakeExe $v3 'three'
    $lab = Join-Path $tmp 'lab.exe'; New-FakeExe $lab 'lab' 'hideout-build: lab-switches=on'
    $data = Join-Path $tmp 'LocalHideout'; New-Item -ItemType Directory $data | Out-Null
    Set-Content (Join-Path $data 'hideout.toml') 'user config'

    # --- dry run changes nothing ---
    $o = Deploy -Exe $v1 -Version 0.1.0 -WhatIf
    Check 'dry run: exit 0, says DRY RUN, plans files, record and shortcut' ($LASTEXITCODE -eq 0 -and $o -match 'DRY RUN' -and $o -match 'plan: files' -and $o -match 'plan: record' -and $o -match 'plan: shortcut')
    Check 'dry run: no folder, no key, no shortcut' (-not (Test-Path $root) -and -not (Test-Path $regRoot) -and -not (Test-Path $menu))
    Check 'dry run: says no Startup entry is made' ($o -match 'no Startup entry')

    # --- refusals ---
    $o = Deploy -Exe $lab -Version 0.1.0
    Check 'a lab-switches exe is refused, nothing written' ($LASTEXITCODE -eq 1 -and $o -match 'REFUSED' -and -not (Test-Path $root) -and -not (Test-Path $regRoot))
    $o = Deploy -Exe (Join-Path $tmp 'nope.exe') -Version 0.1.0
    Check 'missing exe refused' ($LASTEXITCODE -eq 1 -and $o -match 'REFUSED.*not found')
    $o = Deploy -Exe $v1 -Version 1.2
    Check 'bad version refused' ($LASTEXITCODE -eq 1 -and $o -match 'REFUSED.*MAJOR')
    $o = Invoke-HiddenText $ps @('-NoProfile', '-File', $deploy, '-Exe', $v1, '-Root', '\\server\share\Hideout', '-RegistryRoot', $regRoot, '-StartMenuDir', $menu)
    Check 'UNC root refused' ($LASTEXITCODE -ne 0 -and -not (Test-Path $regRoot))
    $o = Invoke-HiddenText $ps @('-NoProfile', '-File', $deploy, '-Exe', $v1, '-Root', $root, '-RegistryRoot', 'HKLM:\Software\Hideout', '-StartMenuDir', $menu)
    Check 'a registry root outside HKCU refused' ($LASTEXITCODE -ne 0 -and -not (Test-Path $root))

    # --- first deploy: what the MSI records ---
    $o = Deploy -Exe $v1 -Version 0.1.0
    Check 'deploy: exit 0' ($LASTEXITCODE -eq 0 -and $o -match 'deployed Hideout 0.1.0')
    Check 'deploy: hideout.exe and LICENSE-hideout in the root' ((Text-Of "$root\hideout.exe") -eq (Text-Of $v1) -and (Test-Path "$root\LICENSE-hideout"))
    $p = Get-ItemProperty $key
    Check 'record: App is the folder with a trailing backslash' ($p.App -eq "$root\")
    Check 'record: Exe, Version, Shortcut=1 (DWORD) as the MSI writes them' ($p.Exe -eq "$root\hideout.exe" -and $p.Version -eq '0.1.0' -and $p.Shortcut -eq 1 -and (Get-Item $key).GetValueKind('Shortcut') -eq 'DWord')
    Check 'record: nothing else in the key' (@((Get-Item $key).GetValueNames()).Count -eq 4)
    $lnk = (New-Object -ComObject WScript.Shell).CreateShortcut("$menu\Hideout.lnk")
    Check 'Start menu shortcut points at the exe' ($lnk.TargetPath -eq "$root\hideout.exe")
    Check 'no previous folder on a first install' ((Prev-Count) -eq 0)
    Check 'nothing at sign-in: no Startup folder made, no Run value in the scratch root' (-not (Test-Path $startup) -and -not (Get-ItemProperty $regRoot -ErrorAction SilentlyContinue | Get-Member -Name Run -ErrorAction SilentlyContinue))

    # --- idempotent ---
    $before = (Get-FileHash "$root\hideout.exe").Hash
    $o = Deploy -Exe $v1 -Version 0.1.0
    Check 're-run with the same exe: exit 0, nothing to change, no previous folder' ($LASTEXITCODE -eq 0 -and $o -match 'already deployed' -and (Prev-Count) -eq 0 -and (Get-FileHash "$root\hideout.exe").Hash -eq $before)
    Remove-Item "$menu\Hideout.lnk"
    $o = Deploy -Exe $v1 -Version 0.1.0
    Check 're-run repairs a missing shortcut only' ($LASTEXITCODE -eq 0 -and (Test-Path "$menu\Hideout.lnk") -and (Prev-Count) -eq 0)

    # --- update keeps the previous version ---
    $o = Deploy -Exe $v2 -Version 0.2.0
    Check 'update: new exe in place, record at 0.2.0' ($LASTEXITCODE -eq 0 -and (Text-Of "$root\hideout.exe") -eq (Text-Of $v2) -and (Get-ItemProperty $key).Version -eq '0.2.0')
    $prev = @(Get-ChildItem "$root\previous" -Directory)
    Check 'update: the old exe is kept in previous\<stamp>-0.1.0 with its record' ($prev.Count -eq 1 -and $prev[0].Name -match '-0\.1\.0$' -and (Text-Of "$($prev[0].FullName)\hideout.exe") -eq (Text-Of $v1) -and (Get-Content -Raw "$($prev[0].FullName)\record.json") -match '0\.1\.0')
    $o = Deploy -Exe $v3 -Version 0.3.0
    Check 'second update: both older versions kept' ((Prev-Count) -eq 2 -and (Text-Of "$root\hideout.exe") -eq (Text-Of $v3))

    # --- rollback ---
    $o = Back -WhatIf
    Check 'rollback dry run: names the newest kept version, changes nothing' ($LASTEXITCODE -eq 0 -and $o -match 'DRY RUN' -and $o -match '0\.2\.0' -and (Text-Of "$root\hideout.exe") -eq (Text-Of $v3) -and (Prev-Count) -eq 2)
    $o = Back -To 'no-such-folder'
    Check 'rollback to an unknown name refused' ($LASTEXITCODE -eq 1 -and $o -match 'REFUSED' -and (Text-Of "$root\hideout.exe") -eq (Text-Of $v3))
    $o = Back
    Check 'rollback: the 0.2.0 exe is back, record Version follows, App/Exe unchanged' ($LASTEXITCODE -eq 0 -and (Text-Of "$root\hideout.exe") -eq (Text-Of $v2) -and (Get-ItemProperty $key).Version -eq '0.2.0' -and (Get-ItemProperty $key).Exe -eq "$root\hideout.exe")
    $rb = @(Get-ChildItem "$root\previous" -Directory | Where-Object { $_.Name -match 'rolled-back$' })
    Check 'rollback: the replaced 0.3.0 exe is kept, nothing deleted (3 kept folders)' ($rb.Count -eq 1 -and (Text-Of "$($rb[0].FullName)\hideout.exe") -eq (Text-Of $v3) -and (Prev-Count) -eq 3)

    # --- remove ---
    $o = Back -Remove -WhatIf
    Check 'remove dry run: plans, changes nothing' ($LASTEXITCODE -eq 0 -and $o -match 'DRY RUN' -and (Test-Path "$root\hideout.exe") -and (Test-Path $key) -and (Test-Path "$menu\Hideout.lnk"))
    $o = Back -Remove
    Check 'remove: exe, license, shortcut and the Installer key are gone' ($LASTEXITCODE -eq 0 -and -not (Test-Path "$root\hideout.exe") -and -not (Test-Path "$root\LICENSE-hideout") -and -not (Test-Path "$menu\Hideout.lnk") -and -not (Test-Path $key))
    Check 'remove: previous versions kept; user data untouched' ((Prev-Count) -eq 3 -and (Get-Content (Join-Path $data 'hideout.toml')) -eq 'user config')
    $o = Back -Remove
    Check 'remove again: nothing to remove, exit 0' ($LASTEXITCODE -eq 0 -and $o -match 'nothing to remove')
    $o = Deploy -Exe $v3 -Version 0.3.0
    Check 'deploy after remove works again' ($LASTEXITCODE -eq 0 -and (Get-ItemProperty $key).Version -eq '0.3.0')
    Set-ItemProperty $key -Name Exe -Value 'C:\Elsewhere\hideout.exe'
    $o = Back -Remove
    Check 'remove leaves a record that names another exe' ($LASTEXITCODE -eq 0 -and (Get-ItemProperty $key).Exe -eq 'C:\Elsewhere\hideout.exe')

    # --- default version comes from the crate ---
    $o = Deploy -Exe $v1 -WhatIf
    $cv = (Select-String -Path (Join-Path $here '..\..\crates\hideout\Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    Check 'default version is the hideout crate version' ($o -match [regex]::Escape("Version=$cv"))

    # --- static: the scripts never start a window, a process of Hideout, or write outside per-user places ---
    $src = (Get-Content -Raw $deploy) + (Get-Content -Raw $back) + (Get-Content -Raw (Join-Path $here 'deploy-hideout-common.ps1'))
    $src = (($src -split "`n") | Where-Object { $_.TrimStart() -notmatch '^#' }) -join "`n"   # code only, not the comments
    Check 'scripts: no process-start cmdlet, no shell wrapper, no HKLM, no service or Run key, no Startup write' (-not ($src -match ('Start-' + 'Process') + '|cmd(\.exe)? /' + 'c|' + 'HKLM:|HKEY_LOCAL_MACHINE|New-Service|sc\.exe|CurrentVersion\\Run|Set-Content[^\r\n]*Startup'))
    Check 'scripts: only the hub may launch hideout.exe, and only for --autostart-remove' (([regex]::Matches($src, 'Invoke-Bounded -File \$paths\.Exe')).Count -eq 1 -and $src -match '--autostart-remove')

    # --- the real record never changed ---
    Check 'the real HKCU\Software\Hideout\Installer is unchanged' ((Snap-Real) -eq $realBefore)
}
finally {
    Remove-Item -LiteralPath $regRoot -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($fails) { Write-Host "$fails FAILED"; exit 1 }
Write-Host 'all passed'
