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

    # --- apps beside Hideout (shipped-apps.json; A3 S6): exactly the named files, never a test program ---
    $root2 = Join-Path $tmp 'Programs2\Hideout'
    $menu2 = Join-Path $tmp 'StartMenu2'
    $regRoot2 = $regRoot + '-apps'
    function D2 { Invoke-HiddenText $ps (@('-NoProfile', '-File', $deploy, '-Root', $root2, '-RegistryRoot', $regRoot2, '-StartMenuDir', $menu2) + $args) }
    function B2 { Invoke-HiddenText $ps (@('-NoProfile', '-File', $back, '-Root', $root2, '-RegistryRoot', $regRoot2, '-StartMenuDir', $menu2, '-StartupDir', $startup) + $args) }
    $mark = 'hideout-app: hideout.workbench; profile=release'
    # A fake program with the smallest Windows program header the check reads: 'MZ', e_lfanew = 0x40, 'PE\0\0'.
    function New-FakeApp([string]$dir, [string]$text, [string]$name = 'hideout-workbench.exe', [string]$m = $mark, [switch]$NoHeader) {
        New-Item -ItemType Directory -Force $dir | Out-Null
        $p = Join-Path $dir $name
        $head = New-Object byte[] 0x44
        $head[0] = 0x4D; $head[1] = 0x5A; [BitConverter]::GetBytes([int]0x40).CopyTo($head, 0x3C); $head[0x40] = 0x50; $head[0x41] = 0x45
        $body = [Text.Encoding]::ASCII.GetBytes(" fake app $text`n$m`n")
        [IO.File]::WriteAllBytes($p, $(if ($NoHeader) { [Text.Encoding]::ASCII.GetBytes("MZ fake app $text`n$m`n") } else { [byte[]]($head + $body) })); $p
    }
    $wb1 = New-FakeApp (Join-Path $tmp 'wb1') 'one'
    $wb2 = New-FakeApp (Join-Path $tmp 'wb2') 'two'
    $noMark = New-FakeApp (Join-Path $tmp 'nomark') 'test program' 'hideout-workbench.exe' 'nothing'
    $wrongName = New-FakeApp (Join-Path $tmp 'fake') 'fake agent' 'fake_acp.exe'
    $debugBuild = New-FakeApp (Join-Path $tmp 'debug') 'debug build' 'hideout-workbench.exe' 'hideout-app: hideout.workbench; profile=debug'
    $noHeader = New-FakeApp (Join-Path $tmp 'text') 'a text file holding the mark' 'hideout-workbench.exe' $mark -NoHeader
    $repoManifest = Join-Path $here '..\..\crates\hideout-workbench\module.toml'
    $app2 = Join-Path $root2 'apps\workbench'
    function Prev2 { if (Test-Path "$root2\previous") { @(Get-ChildItem "$root2\previous" -Directory | Sort-Object Name) } else { @() } }

    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$wb1" -WhatIf
    Check 'apps dry run: plans the Workbench, writes nothing' ($LASTEXITCODE -eq 0 -and $o -match 'plan: app\s+workbench: copy hideout-workbench\.exe and module\.toml' -and -not (Test-Path $root2))
    $o = D2 -Build -WhatIf
    Check 'apps: -Build plans the Workbench build in its own workspace' ($LASTEXITCODE -eq 0 -and $o -match 'cargo build --release --locked --manifest-path \S*hideout-acp\\Cargo\.toml -p hideout-workbench' -and -not (Test-Path $root2))
    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "nope=$wb1"
    Check 'apps: an unknown app folder is refused' ($LASTEXITCODE -eq 1 -and $o -match 'REFUSED.*nope' -and -not (Test-Path $root2))
    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$wrongName"
    Check 'apps: a program of another name (a test program) is refused' ($LASTEXITCODE -eq 1 -and $o -match 'REFUSED.*must be named hideout-workbench\.exe' -and -not (Test-Path $root2))
    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$noMark"
    Check 'apps: a hideout-workbench.exe without the mark is refused, nothing written' ($LASTEXITCODE -eq 1 -and $o -match 'REFUSED.*not a Windows program carrying' -and -not (Test-Path $root2))
    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$debugBuild"
    Check 'apps: a debug build (profile=debug) is refused, nothing written' ($LASTEXITCODE -eq 1 -and $o -match 'REFUSED.*not a Windows program carrying' -and -not (Test-Path $root2))
    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$noHeader"
    Check 'apps: a file holding the mark but no program header is refused, nothing written' ($LASTEXITCODE -eq 1 -and $o -match 'REFUSED.*not a Windows program carrying' -and -not (Test-Path $root2))

    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$wb1"
    $names = @(Get-ChildItem $app2 -Force | ForEach-Object Name | Sort-Object)
    Check 'apps: deploy places exactly hideout-workbench.exe and module.toml' ($LASTEXITCODE -eq 0 -and ($names -join ',') -eq 'hideout-workbench.exe,module.toml')
    Check 'apps: the program is the one given, the manifest is the repo''s' ((Text-Of "$app2\hideout-workbench.exe") -eq (Text-Of $wb1) -and (Get-FileHash "$app2\module.toml").Hash -eq (Get-FileHash $repoManifest).Hash)
    Check 'apps: nothing else under apps, no previous folder on a first deploy' (@(Get-ChildItem "$root2\apps").Count -eq 1 -and (Prev2).Count -eq 0)
    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$wb1"
    Check 'apps: the same files again change nothing' ($LASTEXITCODE -eq 0 -and $o -match 'already deployed' -and (Prev2).Count -eq 0)

    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$wb2"
    $p = Prev2
    Check 'apps: only the app changed: new program in place, hideout.exe untouched' ($LASTEXITCODE -eq 0 -and (Text-Of "$app2\hideout-workbench.exe") -eq (Text-Of $wb2) -and (Text-Of "$root2\hideout.exe") -eq (Text-Of $v1))
    Check 'apps: the old program is kept with a copy of the unchanged exe' ($p.Count -eq 1 -and (Text-Of "$($p[0].FullName)\apps\workbench\hideout-workbench.exe") -eq (Text-Of $wb1) -and (Text-Of "$($p[0].FullName)\hideout.exe") -eq (Text-Of $v1) -and (Test-Path "$($p[0].FullName)\apps\workbench\module.toml"))
    $firstKept = $p[0].Name

    $o = D2 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    $p = Prev2
    $snap = $p | Where-Object { $_.Name -ne $firstKept } | Select-Object -First 1
    Check 'apps: an exe update keeps the unchanged app in place and in the kept folder' ($LASTEXITCODE -eq 0 -and $p.Count -eq 2 -and (Text-Of "$app2\hideout-workbench.exe") -eq (Text-Of $wb2) -and (Text-Of "$($snap.FullName)\apps\workbench\hideout-workbench.exe") -eq (Text-Of $wb2) -and (Text-Of "$($snap.FullName)\hideout.exe") -eq (Text-Of $v1))

    $o = B2 -To $firstKept -WhatIf
    Check 'apps: rollback dry run names the app going back' ($LASTEXITCODE -eq 0 -and $o -match 'plan: app\s+workbench: the kept hideout-workbench\.exe' -and (Text-Of "$app2\hideout-workbench.exe") -eq (Text-Of $wb2))
    $o = B2 -To $firstKept
    $rb = @(Prev2 | Where-Object { $_.Name -match 'rolled-back$' })
    Check 'apps: rollback puts back that version''s exe and app' ($LASTEXITCODE -eq 0 -and (Text-Of "$root2\hideout.exe") -eq (Text-Of $v1) -and (Text-Of "$app2\hideout-workbench.exe") -eq (Text-Of $wb1))
    Check 'apps: the replaced exe and app are kept in the rolled-back folder' ($rb.Count -eq 1 -and (Text-Of "$($rb[0].FullName)\hideout.exe") -eq (Text-Of $v2) -and (Text-Of "$($rb[0].FullName)\apps\workbench\hideout-workbench.exe") -eq (Text-Of $wb2))

    # A program that can't be deleted (held open here, as a running one would be): not reported as removed.
    $hold = [IO.File]::Open("$app2\hideout-workbench.exe", 'Open', 'Read', 'None')
    try { $o = B2 -Remove } finally { $hold.Dispose() }
    Check 'apps: remove with the program in use says what is left and exits 1' ($LASTEXITCODE -eq 1 -and $o -match 'NOT REMOVED: \S*hideout-workbench\.exe' -and $o -notmatch 'removed Hideout' -and (Test-Path "$app2\hideout-workbench.exe"))
    Remove-Item "$app2\hideout-workbench.exe"
    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$wb1"
    Set-Content "$app2\notes.txt" 'the user''s own file'
    $o = B2 -Remove
    Check 'apps: remove deletes only the two named files' ($LASTEXITCODE -eq 0 -and -not (Test-Path "$app2\hideout-workbench.exe") -and -not (Test-Path "$app2\module.toml") -and (Test-Path "$app2\notes.txt"))
    Remove-Item "$app2\notes.txt"
    $o = D2 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$wb1"
    $o = B2 -Remove
    Check 'apps: remove takes the emptied app folders away' ($LASTEXITCODE -eq 0 -and -not (Test-Path "$root2\apps"))


    # --- interrupted swap (#2120): fault hooks (test mode only), a kill mid-swap, recovery as one set ---
    $root3 = Join-Path $tmp 'Programs3\Hideout'; $menu3 = Join-Path $tmp 'StartMenu3'; $regRoot3 = $regRoot + '-swap'
    $key3 = "$regRoot3\Installer"; $app3 = Join-Path $root3 'apps\workbench'
    $env:FOXGLOVE_TEST_MODE = '1'
    function D3 { Invoke-HiddenText $ps (@('-NoProfile', '-File', $deploy, '-Root', $root3, '-RegistryRoot', $regRoot3, '-StartMenuDir', $menu3) + $args) }
    function B3 { Invoke-HiddenText $ps (@('-NoProfile', '-File', $back, '-Root', $root3, '-RegistryRoot', $regRoot3, '-StartMenuDir', $menu3, '-StartupDir', $startup) + $args) }
    function Reset3 {
        $env:FOXGLOVE_FAULT = $null; $env:FOXGLOVE_FAULT_HANG = $null
        Remove-Item -LiteralPath $root3, $menu3, $regRoot3 -Recurse -Force -ErrorAction SilentlyContinue
        $null = D3 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$wb1"
    }
    # the set is whole: hub, app program, manifest and record agree (hub text / app text / record version)
    function Set3([string]$hub, [string]$app, [string]$ver) {
        (Text-Of "$root3\hideout.exe") -eq $hub -and (Text-Of "$app3\hideout-workbench.exe") -eq $app -and (Test-Path "$app3\module.toml") -and
            (Get-ItemProperty $key3).Version -eq $ver -and -not (Test-Path "$root3\swap.json") -and -not (Test-Path "$root3\hideout.exe.new")
    }
    $t1 = Text-Of $v1; $t2 = Text-Of $v2; $a1 = Text-Of $wb1; $a2 = Text-Of $wb2
    Reset3
    Set-Content "$app3\notes.txt" 'user file'

    $env:FOXGLOVE_FAULT = 'save-after-hub'
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 D1: failure after the old hub moved: the catch puts the whole v1 set back (hub exists, record agrees)' ($LASTEXITCODE -ne 0 -and (Set3 $t1 $a1 '0.1.0') -and (Test-Path "$app3\notes.txt"))
    $env:FOXGLOVE_FAULT = $null
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 D1: the next deploy goes through; the half-made kept folder is not a rollback target, no stray .old file' ($LASTEXITCODE -eq 0 -and (Set3 $t2 $a2 '0.2.0') -and -not @(Get-ChildItem $app3 -Filter '*.old-*').Count)
    $o = B3
    Check '2120 D1: rollback picks the complete folder (v1 set back), a second rollback is harmless and never removes the live app' ($LASTEXITCODE -eq 0 -and (Set3 $t1 $a1 '0.1.0'))
    $o = B3
    Check '2120 D1: second rollback: app and manifest still there, set still v1' ($LASTEXITCODE -eq 0 -and (Set3 $t1 $a1 '0.1.0') -and (Test-Path "$app3\notes.txt"))

    Reset3
    $env:FOXGLOVE_FAULT = 'save-after-apps'
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 D2: failure after hub and app moved, before record.json: v1 set restored as a whole' ($LASTEXITCODE -ne 0 -and (Set3 $t1 $a1 '0.1.0'))

    Reset3
    $env:FOXGLOVE_FAULT = 'deploy-after-app-program'
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 D3: failure after the new app installs, before its manifest: v1 hub, app, manifest and record back together' ($LASTEXITCODE -ne 0 -and (Set3 $t1 $a1 '0.1.0') -and (Get-FileHash "$app3\module.toml").Hash -eq (Get-FileHash $repoManifest).Hash)
    $env:FOXGLOVE_FAULT = $null
    Reset3; $env:FOXGLOVE_FAULT = 'deploy-after-app-program'
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"; $env:FOXGLOVE_FAULT = $null
    $o = B3; $c1 = $LASTEXITCODE; $o = B3
    Check '2120 D3: rollback twice after the undone deploy: nothing complete to go to, refused, live set untouched' ($c1 -eq 1 -and $LASTEXITCODE -eq 1 -and (Set3 $t1 $a1 '0.1.0'))
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 D3: a second recovery (plain redeploy) is harmless and converges on v2' ($LASTEXITCODE -eq 0 -and (Set3 $t2 $a2 '0.2.0'))
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 D3: and then a no-op' ($o -match 'already deployed' -and (Set3 $t2 $a2 '0.2.0'))

    # rollback with the apps already moved (the new hub is in, the app program is gone): the catch restores hub AND app
    Reset3
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    $env:FOXGLOVE_FAULT = 'rollback-after-save'
    $o = B3
    Check '2120 R1: rollback fails after Save-Previous moved hub and app: the v2 set comes back whole (not hub only)' ($LASTEXITCODE -ne 0 -and (Set3 $t2 $a2 '0.2.0'))
    $env:FOXGLOVE_FAULT = 'rollback-after-app-program'
    $o = B3
    Check '2120 R3: rollback fails after the old app program is back, before its manifest: whole v2 set again' ($LASTEXITCODE -ne 0 -and (Set3 $t2 $a2 '0.2.0'))
    $env:FOXGLOVE_FAULT = $null
    $o = B3
    Check '2120 R1: the rollback then goes through to v1' ($LASTEXITCODE -eq 0 -and (Set3 $t1 $a1 '0.1.0'))


    # (1) app-only deploy that fails, then a plain rollback: the voided kept folder is never a target, the live app stays
    Reset3
    $env:FOXGLOVE_FAULT = 'deploy-after-app-program'
    $o = D3 -Exe $v1 -Version 0.1.0 -AppExe "workbench=$wb2"; $env:FOXGLOVE_FAULT = $null
    Check '2120 H1: app-only deploy fails: v1 set back' ($LASTEXITCODE -ne 0 -and (Set3 $t1 $a1 '0.1.0'))
    $kv = @(Get-ChildItem "$root3\previous" -Directory)
    Check '2120 H1: its kept folder is voided (interrupted.marker, no complete.marker)' ($kv.Count -eq 1 -and (Test-Path "$($kv[0].FullName)\interrupted.marker") -and -not (Test-Path "$($kv[0].FullName)\complete.marker"))
    $o = B3; $o2 = B3
    Check '2120 H1: plain rollback twice refuses; the live app and manifest stay' ($LASTEXITCODE -eq 1 -and (Set3 $t1 $a1 '0.1.0') -and -not @(Get-ChildItem "$root3\previous" -Directory | Where-Object { $_.Name -match 'rolled-back' }).Count)

    # (2) a swap.json left after a completed swap: loud failure, and what the next run does
    Reset3
    $env:FOXGLOVE_FAULT = 'complete-swap'
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"; $env:FOXGLOVE_FAULT = $null
    Check '2120 M2: swap.json that cannot be removed after a good swap: loud failure naming the file' ($LASTEXITCODE -ne 0 -and $o -match 'could not be removed' -and (Test-Path "$root3\swap.json") -and (Text-Of "$root3\hideout.exe") -eq $t2)
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 M2: the next run undoes it, then deploys again: one whole v2 set, swap.json gone' ($LASTEXITCODE -eq 0 -and $o -match 'recovered' -and (Set3 $t2 $a2 '0.2.0'))
    # a live file that is neither the placed one nor the kept one is never overwritten
    Reset3
    $hang = Join-Path $tmp 'hang-m2'
    $env:FOXGLOVE_FAULT = 'deploy-after-app-program'; $env:FOXGLOVE_FAULT_HANG = $hang
    $proc = Start-Hidden -File $ps -Arguments @('-NoProfile', '-File', $deploy, '-Exe', $v2, '-Version', '0.2.0', '-AppExe', "workbench=$wb2", '-Root', $root3, '-RegistryRoot', $regRoot3, '-StartMenuDir', $menu3)
    $until = (Get-Date).AddSeconds(60); while (-not (Test-Path $hang) -and -not $proc.HasExited -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 200 }
    # (3) a second run while the first holds the swap: refused, nothing undone
    $env:FOXGLOVE_FAULT = $null; $env:FOXGLOVE_FAULT_HANG = $null
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 M3: a second deploy while one runs is refused and does not undo it' ($LASTEXITCODE -eq 1 -and $o -match 'another deploy or rollback is running' -and (Test-Path "$root3\swap.json"))
    $o = B3
    Check '2120 M3: a rollback while a deploy runs is refused too' ($LASTEXITCODE -eq 1 -and $o -match 'another deploy or rollback is running' -and (Test-Path "$root3\swap.json"))
    if (-not $proc.HasExited) { $proc.Kill() }; $proc.WaitForExit(10000) | Out-Null
    Set-Content "$app3\hideout-workbench.exe" 'someone else wrote this'
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 M2: a live app that is not the placed file stops the recovery: refused, file and swap.json kept' ($LASTEXITCODE -eq 1 -and $o -match 'could not be undone' -and (Test-Path "$root3\swap.json") -and (Get-Content -Raw "$app3\hideout-workbench.exe") -match 'someone else' -and $o -match [regex]::Escape("To discard it (only if you are sure the live files are right), delete $root3\swap.json, then run again"))
    Remove-Item "$root3\swap.json" -Force

    # the lock is given back when the script ends, also run with & in a shell that stays alive
    $common = Join-Path $here 'deploy-hideout-common.ps1'
    foreach ($sc in @(@($deploy, "-Exe '$v1' -Version 0.1.0 -AppExe 'workbench=$wb1' -WhatIf"), @($back, '-WhatIf -StartupDir ' + "'$startup'"), @($back, '-Remove -WhatIf -StartupDir ' + "'$startup'"), @($deploy, "-Exe '$tmp\nope.exe' -Version 0.1.0"))) {
        $o = Invoke-HiddenText $ps @('-NoProfile', '-Command', "`$null = & '$($sc[0])' $($sc[1]) -Root '$root3' -RegistryRoot '$regRoot3' -StartMenuDir '$menu3'; . '$common'; `"LOCK=`" + (Enter-SwapLock '$root3')")
        Check "2120 lock released after a run of $(Split-Path -Leaf $sc[0]) $($sc[1].Split(' ')[0]) with & in a live shell" ($o -match 'LOCK=True')
    }

    # (5) swap.json that is not usable or not this install's
    Reset3
    Set-Content "$root3\swap.json" '{ not json'
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 L5: a corrupt swap.json is moved aside, never reported as recovered; the deploy goes on' ($LASTEXITCODE -eq 0 -and $o -match 'unreadable' -and $o -notmatch 'recovered:' -and @(Get-ChildItem $root3 -Filter 'swap.json.unreadable-*').Count -eq 1 -and (Set3 $t2 $a2 '0.2.0'))
    Reset3
    $else = Join-Path $tmp 'elsewhere'; New-Item -ItemType Directory $else -Force | Out-Null
    ([ordered]@{ op = 'deploy'; kept = $else; copyExe = $false; apps = @(); installing = @(); placed = @(); record = @{ Exe = "$root3\hideout.exe" } } | ConvertTo-Json -Depth 4) | Set-Content "$root3\swap.json"
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 L5: a swap.json whose kept folder is outside <Root>\previous is refused, kept, nothing changed' ($LASTEXITCODE -eq 1 -and $o -match "not this install" -and $o -match 'To discard it' -and (Test-Path "$root3\swap.json") -and (Text-Of "$root3\hideout.exe") -eq $t1 -and (Test-Path $else))
    $kk = New-Item -ItemType Directory "$root3\previous\x" -Force
    ([ordered]@{ op = 'deploy'; kept = $kk.FullName; copyExe = $false; apps = @(); installing = @(); placed = @(); record = @{ Exe = 'C:\Other\hideout.exe' } } | ConvertTo-Json -Depth 4) | Set-Content "$root3\swap.json"
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    Check '2120 L5: a swap.json naming another exe is refused, kept' ($LASTEXITCODE -eq 1 -and $o -match 'not this install' -and (Test-Path "$root3\swap.json"))
    Remove-Item "$root3\swap.json" -Force

    # (6) an app new in this deploy plus a hub change: undone together (the new app moved aside, never deleted)
    Reset3
    Remove-Item "$app3\hideout-workbench.exe", "$app3\module.toml", "$app3\notes.txt" -Force -ErrorAction SilentlyContinue
    $env:FOXGLOVE_FAULT = 'deploy-after-app-program'
    $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"; $env:FOXGLOVE_FAULT = $null
    Check '2120 L6: new app + hub change fails: old hub and record back, the new app program moved aside (.old), not left beside the old hub' ($LASTEXITCODE -ne 0 -and (Text-Of "$root3\hideout.exe") -eq $t1 -and (Get-ItemProperty $key3).Version -eq '0.1.0' -and -not (Test-Path "$app3\hideout-workbench.exe") -and -not (Test-Path "$app3\module.toml") -and @(Get-ChildItem $app3 -Filter '*.old-*').Count -eq 1)

    # rollback failing inside Save-Previous after the hub moved
    Reset3; $null = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    $env:FOXGLOVE_FAULT = 'save-after-hub'
    $o = B3; $env:FOXGLOVE_FAULT = $null
    Check '2120 R2: rollback fails inside Save-Previous after the hub moved: the v2 set is whole again' ($LASTEXITCODE -ne 0 -and (Set3 $t2 $a2 '0.2.0'))
    $o = B3
    Check '2120 R2: the rollback then works and a second one is harmless' ($LASTEXITCODE -eq 0 -and (Set3 $t1 $a1 '0.1.0'))
    $o = B3
    Check '2120 R2: second rollback leaves the v1 set' ($LASTEXITCODE -eq 0 -and (Set3 $t1 $a1 '0.1.0'))

    # a kill mid-swap bypasses every catch: swap.json stays and the next deploy undoes it first
    foreach ($case in @(@{ Fault = 'save-after-hub'; Op = 'deploy' }, @{ Fault = 'save-after-apps'; Op = 'deploy' }, @{ Fault = 'deploy-after-app-program'; Op = 'deploy' }, @{ Fault = 'rollback-after-app-program'; Op = 'rollback' })) {
        Reset3
        if ($case.Op -eq 'rollback') { $null = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2" }
        $flag = Join-Path $tmp ('hang-' + $case.Fault)
        $env:FOXGLOVE_FAULT = $case.Fault; $env:FOXGLOVE_FAULT_HANG = $flag
        $args3 = if ($case.Op -eq 'deploy') { @('-File', $deploy, '-Exe', $v2, '-Version', '0.2.0', '-AppExe', "workbench=$wb2", '-Root', $root3, '-RegistryRoot', $regRoot3, '-StartMenuDir', $menu3) }
                 else { @('-File', $back, '-Root', $root3, '-RegistryRoot', $regRoot3, '-StartMenuDir', $menu3, '-StartupDir', $startup) }
        $proc = Start-Hidden -File $ps -Arguments (@('-NoProfile') + $args3)
        $until = (Get-Date).AddSeconds(60)
        while (-not (Test-Path $flag) -and -not $proc.HasExited -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 200 }
        $hung = Test-Path $flag
        if (-not $proc.HasExited) { $proc.Kill() }
        $proc.WaitForExit(10000) | Out-Null
        $env:FOXGLOVE_FAULT = $null; $env:FOXGLOVE_FAULT_HANG = $null
        Check "2120 kill ($($case.Fault)): the script was killed mid-swap and left swap.json" ($hung -and (Test-Path "$root3\swap.json"))
        $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
        Check "2120 kill ($($case.Fault)): the next deploy recovers, then converges on one whole v2 set" ($LASTEXITCODE -eq 0 -and $o -match 'recovered' -and (Set3 $t2 $a2 '0.2.0'))
        $o = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
        Check "2120 kill ($($case.Fault)): a second recovery is harmless (no-op)" ($LASTEXITCODE -eq 0 -and $o -match 'already deployed' -and $o -notmatch 'recovered' -and (Set3 $t2 $a2 '0.2.0'))
        $o = B3; $c1 = $LASTEXITCODE; $s1 = Set3 $t1 $a1 '0.1.0'; $o = B3
        Check "2120 kill ($($case.Fault)): rollback twice afterwards: v1 set, then harmless again" ($c1 -eq 0 -and $s1 -and $LASTEXITCODE -eq 0 -and (Set3 $t1 $a1 '0.1.0'))
    }
    # (4) rollback right after an interrupted deploy: the recovery is the step back; it stops there
    Reset3; $null = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    $flag = Join-Path $tmp 'hang-m4'
    $env:FOXGLOVE_FAULT = 'deploy-after-app-program'; $env:FOXGLOVE_FAULT_HANG = $flag
    $proc = Start-Hidden -File $ps -Arguments @('-NoProfile', '-File', $deploy, '-Exe', $v3, '-Version', '0.3.0', '-AppExe', "workbench=$wb1", '-Root', $root3, '-RegistryRoot', $regRoot3, '-StartMenuDir', $menu3)
    $until = (Get-Date).AddSeconds(60); while (-not (Test-Path $flag) -and -not $proc.HasExited -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 200 }
    if (-not $proc.HasExited) { $proc.Kill() }; $proc.WaitForExit(10000) | Out-Null
    $env:FOXGLOVE_FAULT = $null; $env:FOXGLOVE_FAULT_HANG = $null
    $o = B3
    Check '2120 M4: rollback after an interrupted deploy recovers to v2 and stops (exit 0, says run again), no extra step back' ($LASTEXITCODE -eq 0 -and $o -match 'recovered to 0\.2\.0; run rollback again' -and (Set3 $t2 $a2 '0.2.0'))
    $o = B3
    Check '2120 M4: the next rollback goes back to v1' ($LASTEXITCODE -eq 0 -and (Set3 $t1 $a1 '0.1.0'))
    # a killed rollback: the next ROLLBACK recovers too, then rolls back
    Reset3; $null = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"
    $flag = Join-Path $tmp 'hang-rb2'
    $env:FOXGLOVE_FAULT = 'rollback-after-save'; $env:FOXGLOVE_FAULT_HANG = $flag
    $proc = Start-Hidden -File $ps -Arguments @('-NoProfile', '-File', $back, '-Root', $root3, '-RegistryRoot', $regRoot3, '-StartMenuDir', $menu3, '-StartupDir', $startup)
    $until = (Get-Date).AddSeconds(60)
    while (-not (Test-Path $flag) -and -not $proc.HasExited -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 200 }
    if (-not $proc.HasExited) { $proc.Kill() }
    $proc.WaitForExit(10000) | Out-Null
    $env:FOXGLOVE_FAULT = $null; $env:FOXGLOVE_FAULT_HANG = $null
    $o = B3
    Check '2120 kill (rollback-after-save): the next rollback recovers the v2 set and stops there' ($LASTEXITCODE -eq 0 -and $o -match 'recovered' -and (Set3 $t2 $a2 '0.2.0'))
    $o = B3
    Check '2120 kill (rollback-after-save): the rollback after that goes back to v1' ($LASTEXITCODE -eq 0 -and (Set3 $t1 $a1 '0.1.0'))
    $o = B3 -WhatIf
    Check '2120: dry run with nothing pending says nothing about recovery and changes nothing' ($LASTEXITCODE -eq 0 -and $o -notmatch 'interrupted' -and (Set3 $t1 $a1 '0.1.0'))
    $env:FOXGLOVE_TEST_MODE = $null
    Check '2120: without test mode the fault hook does nothing' ($(try { $env:FOXGLOVE_FAULT = 'save-after-hub'; $r = D3 -Exe $v2 -Version 0.2.0 -AppExe "workbench=$wb2"; $LASTEXITCODE -eq 0 } finally { $env:FOXGLOVE_FAULT = $null }))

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
    Remove-Item -LiteralPath ($regRoot + '-apps') -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath ($regRoot + '-swap') -Recurse -Force -ErrorAction SilentlyContinue
    $env:FOXGLOVE_TEST_MODE = $null; $env:FOXGLOVE_FAULT = $null; $env:FOXGLOVE_FAULT_HANG = $null
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($fails) { Write-Host "$fails FAILED"; exit 1 }
Write-Host 'all passed'
