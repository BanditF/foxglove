# MIT. Window-free tests for scripts\lab\workbench-done.ps1 (A3 S6): fake exes (bytes with the marks), a temp scratch
# folder and a hand-written Workbench store. Nothing here launches a hub, an engine, LM Studio or a window, and no
# process is stopped: -Launch, -Restart and -RestartApp are only run without FOXGLOVE_APP_OK, where they refuse.
#   powershell -File scripts\lab\test-workbench-done.ps1
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$script_ = Join-Path $here 'workbench-done.ps1'
. (Join-Path $here '..\ops\ops-common.ps1')   # Invoke-HiddenText: every child runs with no console window
$fails = 0
function Check([string]$name, $cond) { if ($cond) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:fails++ } }
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("workbench-done-test-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $tmp | Out-Null
$ps = (Get-Command powershell).Source
$savedOk = $env:FOXGLOVE_APP_OK
Remove-Item Env:FOXGLOVE_APP_OK -ErrorAction SilentlyContinue
function Run { Invoke-HiddenText $ps (@('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script_) + $args) }
function Write-Bytes([string]$path, [string]$text) {
    New-Item -ItemType Directory -Force (Split-Path -Parent $path) | Out-Null
    [IO.File]::WriteAllBytes($path, [Text.Encoding]::ASCII.GetBytes($text))
}
# A fake program with the smallest Windows program header the mark check reads: 'MZ', e_lfanew = 0x40, 'PE\0\0'.
function Write-FakePe([string]$path, [string]$text) {
    New-Item -ItemType Directory -Force (Split-Path -Parent $path) | Out-Null
    $head = New-Object byte[] 0x44
    $head[0] = 0x4D; $head[1] = 0x5A; [BitConverter]::GetBytes([int]0x40).CopyTo($head, 0x3C); $head[0x40] = 0x50; $head[0x41] = 0x45
    [IO.File]::WriteAllBytes($path, [byte[]]($head + [Text.Encoding]::ASCII.GetBytes($text)))
}
function Sha([string]$text) {
    $b = [Text.Encoding]::ASCII.GetBytes($text)
    -join ([Security.Cryptography.SHA256]::Create().ComputeHash($b) | ForEach-Object { $_.ToString('x2') })
}
function Add-Line([string]$path, $obj) {
    New-Item -ItemType Directory -Force (Split-Path -Parent $path) | Out-Null
    Add-Content -Encoding UTF8 -LiteralPath $path -Value ($obj | ConvertTo-Json -Compress -Depth 6)
}
try {
    # --- it parses ---
    $errs = $null; $null = [Management.Automation.Language.Parser]::ParseFile($script_, [ref]$null, [ref]$errs)
    Check 'the script parses' ($errs.Count -eq 0)

    # --- the pure parts, dot-sourced (the main does not run) ---
    . $script_
    $pins = Get-EnginePins (Join-Path $here '..\..\crates\hideout-acp\engines\claude-agent-acp\engine.toml')
    Check 'pins: the committed engine.toml pins exactly its two files' (($pins.Keys -join ',') -eq 'claude-agent-acp.exe,claude.exe' -and @($pins.Values | Where-Object { $_ -match '^[0-9a-f]{64}$' }).Count -eq 2)
    $eng = Join-Path $tmp 'engine'
    Write-Bytes "$eng\claude-agent-acp.exe" 'adapter'; Write-Bytes "$eng\claude.exe" 'cli'
    $fakePins = [ordered]@{ 'claude-agent-acp.exe' = (Sha 'adapter'); 'claude.exe' = (Sha 'cli') }
    Check 'engine: exactly the pinned files pass' (@(Test-EngineInstall $eng $fakePins).Count -eq 0)
    Write-Bytes "$eng\extra.dll" 'planted'
    Check 'engine: a file with no pin fails' (@(Test-EngineInstall $eng $fakePins) -match 'no pin: extra\.dll')
    Remove-Item "$eng\extra.dll"
    Write-Bytes "$eng\claude.exe" 'changed'
    Check 'engine: a changed file fails' (@(Test-EngineInstall $eng $fakePins) -match 'differs from its pin: claude\.exe')
    Write-Bytes "$eng\claude.exe" 'cli'
    Check 'engine: a missing folder fails' (@(Test-EngineInstall (Join-Path $tmp 'nope') $fakePins) -match 'no folder')
    $fakeEnv = @{ LOCALAPPDATA = 'C:\Users\u\AppData\Local'; APPDATA = 'C:\Users\u\AppData\Roaming' }
    $refused = 0
    foreach ($bad in 'C:\Users\u\AppData\Local\Hideout', 'C:\Users\u\AppData\Local\Hideout\lab', 'C:\Users\u\AppData\Roaming\Hideout', 'C:\Users\u\AppData\Local\Programs\Hideout\x', 'relative\scratch') {
        try { $null = Resolve-Scratch $bad $fakeEnv } catch { $refused++ }
    }
    Check "scratch: the user's own Hideout folders and a relative path are refused" ($refused -eq 5)
    Check 'scratch: a folder of its own is taken' ((Resolve-Scratch 'C:\lab\wb\' $fakeEnv) -eq 'C:\lab\wb')
    Check 'toml: a path is written as a literal string' ((ConvertTo-TomlLiteral 'C:\a b\x64') -eq "'C:\a b\x64'")
    $q = try { ConvertTo-TomlLiteral "C:\it's"; $false } catch { $true }
    Check 'toml: a quote in a path is refused' $q
    Check 'project key: as the engine names it' ((Get-ProjectKey 'C:\lab\wb\project') -eq 'C--lab-wb-project')
    $stopRefused = 0
    foreach ($n in 'hideout', 'node', 'claude', 'explorer') { try { Stop-ScratchProcess $n $tmp $null } catch { $stopRefused++ } }
    Check 'processes: any name but foxglove or hideout-workbench is refused' ($stopRefused -eq 4)
    $view = Get-UserStoreView @{ LOCALAPPDATA = 'C:\Users\u\AppData\Local' } { param($p) $p -eq '\\localhost\C$\' }
    Check "user store: read through the admin share, so a packaged shell sees the real folder" ($view.Path -eq '\\localhost\C$\Users\u\AppData\Local\Hideout\workbench')
    Check "user store: the handed app-data root is read too" ($view.Root -eq '\\localhost\C$\Users\u\AppData\Local\Hideout\app-data\hideout.workbench')
    $both = Join-Path $tmp 'both'; New-Item -ItemType Directory -Force "$both\old", "$both\new\transcripts" | Out-Null
    Set-Content "$both\new\transcripts\abc.jsonl" 'x'
    Check "user store: a conversation in either of the two folders is known" ((Test-UserStoreHas "$both\old|$both\new" 'abc') -and -not (Test-UserStoreHas "$both\old|$both\new" 'zzz'))
    $view = Get-UserStoreView @{ LOCALAPPDATA = 'C:\Users\u\AppData\Local' } { param($p) $false }
    Check "user store: an unreachable share gives no path and says why" ($null -eq $view.Path -and $view.Note -match "can't be read")
    Check "user store: a LOCALAPPDATA that isn't a local folder gives no path" ($null -eq (Get-UserStoreView @{ LOCALAPPDATA = 'relative' }).Path)
    # -Clean's gate and its delete
    $cs = Join-Path $tmp 'cleanable'
    New-Item -ItemType Directory -Force "$cs\hub" | Out-Null
    $okState = [pscustomobject]@{ kind = 'workbench-done'; engineInstall = (Join-Path $tmp 'engine') }
    Check 'clean: a folder without the marker is kept' ((Test-ScratchDeletable $cs $okState) -match 'no \.workbench-done-scratch')
    Set-Content "$cs\.workbench-done-scratch" 'x'
    Check 'clean: a folder -Prepare made may go' ((Test-ScratchDeletable $cs $okState) -eq '')
    Check "clean: a state.json that isn't this script's keeps it" ((Test-ScratchDeletable $cs ([pscustomobject]@{ kind = 'other' })) -match 'not this script')
    Check 'clean: the repo, a folder holding it, a drive root, the profile and the engine folder are kept' (
        (Test-ScratchDeletable $script:Repo $okState) -match 'holds it' -and (Test-ScratchDeletable (Split-Path -Parent $script:Repo) $okState) -match 'holds it' -and
        (Test-ScratchDeletable 'C:\' $okState) -match 'drive root' -and (Test-ScratchDeletable 'C:\Users\u' $okState -Env @{ USERPROFILE = 'C:\Users\u' }) -match 'profile' -and
        (Test-ScratchDeletable $tmp $okState) -match 'engine folder')
    $outside = Join-Path $tmp 'outside'
    New-Item -ItemType Directory -Force $outside | Out-Null; Set-Content "$outside\keep.txt" 'not the lab''s'
    New-Item -ItemType Directory -Force "$cs\bin\deep" | Out-Null; Set-Content "$cs\bin\deep\a.txt" 'lab'
    $null = New-Item -ItemType Junction -Path "$cs\bin\link" -Target $outside
    Remove-TreeNoFollow $cs
    Check 'clean: the delete removes the folder and a junction inside it, never what the junction points at' (-not (Test-Path $cs) -and (Test-Path "$outside\keep.txt"))
    $L0 = Get-Layout 'C:\lab\wb'
    $steps = Get-Checklist $L0 'workbench-done.ps1'
    $onCall = @($steps | Where-Object { $_ -match '^\s+\d\.' -and $_ -notmatch '-Prepare|-Down' })
    Check 'checklist: every step but -Prepare and -Down is ON-CALL ONLY' ($onCall.Count -eq 7 -and @($onCall | Where-Object { $_ -notmatch 'ON-CALL ONLY' }).Count -eq 0)
    Check 'checklist: a -Check follows each On-call step' (@($steps | Where-Object { $_ -match '-Check (sent|card|allowed|undone|resumed|deleted)$' }).Count -eq 6)

    # --- static: what the script may stop ---
    $code = (Get-Content -Raw $script_) -split "`n" | Where-Object { $_.TrimStart() -notmatch '^#' }
    $code = $code -join "`n"
    $stops = @([regex]::Matches($code, '(?m)^function ([\w-]+)|Stop-Process') | ForEach-Object -Begin { $fn = '' } -Process { if ($_.Groups[1].Success) { $fn = $_.Groups[1].Value } else { $fn } })
    Check 'static: Stop-Process only in Stop-ScratchProcess and Stop-ScratchHub, no taskkill, no kill by name' ((($stops | Sort-Object) -join ',') -eq 'Stop-ScratchHub,Stop-ScratchProcess' -and $code -notmatch 'taskkill|\.Kill\(\)|Stop-Process\s+-Name')
    Check 'static: Stop-ScratchHub stops only hideout at exactly <Scratch>\bin\hideout.exe, a lab build' ($code -match "ProcessName -cne 'hideout' -or \`$path -ine \`$L\.HubExe -or -not \(Test-BytesHold \`$path \`$script:LabMark\)")
    Check 'static: nothing lowers a priority; the lab hub, restored apps and outside starts run at Normal' ($code -notmatch 'BelowNormal|Idle' -and $code -match 'PriorityClass = \[uint32\]32' -and ([regex]::Matches($code, 'Set-NormalPriority')).Count -ge 3)
    Check 'static: -Launch, -Restart and the -Down fallback check for a game' (([regex]::Matches($code, 'Test-GameRuns')).Count -ge 4)
    Check 'static: Stop-ScratchProcess is only called for hideout-workbench' (@([regex]::Matches($code, "Stop-ScratchProcess '([^']+)'") | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique) -join ',' -eq 'hideout-workbench')
    Check 'static: the lab hub is only asked to quit through its tray item' ($code -match "'--lab-do', 'menu-pick', 'Quit Hideout'")

    # --- dry run: nothing written or started ---
    $S = Join-Path $tmp 'scratch'
    $o = Run -Scratch $S
    Check 'dry run without inputs: BLOCKED (exit 2), names what to give, writes nothing' ($LASTEXITCODE -eq 2 -and $o -match 'DRY RUN' -and $o -match 'BLOCKED: give -HideoutExe' -and -not (Test-Path $S))
    Check 'dry run: prints the On-call steps' ($o -match 'ON-CALL ONLY' -and $o -match '-Check deleted')
    $hub = Join-Path $tmp 'build\hideout.exe'; Write-Bytes $hub "MZ hub`nhideout-build: lab-switches=on`n"
    $installed = Join-Path $tmp 'build2\hideout.exe'; Write-Bytes $installed "MZ hub`nhideout-build: lab-switches=off`n"
    $wb = Join-Path $tmp 'wb\hideout-workbench.exe'; Write-FakePe $wb "wb`nhideout-app: hideout.workbench; profile=release`n"
    $wbDebug = Join-Path $tmp 'wbd\hideout-workbench.exe'; Write-FakePe $wbDebug "wb`nhideout-app: hideout.workbench; profile=debug`n"
    $wbText = Join-Path $tmp 'wbt\hideout-workbench.exe'; Write-Bytes $wbText "MZ text`nhideout-app: hideout.workbench; profile=release`n"
    $fake = Join-Path $tmp 'fake\hideout-workbench.exe'; Write-FakePe $fake "fake agent`n"
    $spec = Join-Path $tmp 'engine.toml'
    Set-Content -Encoding UTF8 $spec ("[[files]]`npath = `"claude-agent-acp.exe`"`nsha256 = `"$(Sha 'adapter')`"`n`n[[files]]`npath = `"claude.exe`"`nsha256 = `"$(Sha 'cli')`"`n")
    $o = Run -Scratch $S -HideoutExe $installed -WorkbenchExe $fake -EngineInstall $eng -EngineSpec $spec
    Check 'dry run: an installed hub and a test program fail, nothing written' ($LASTEXITCODE -eq 1 -and $o -match 'is not a lab build' -and $o -match 'is not hideout-workbench\.exe \(a Windows program' -and -not (Test-Path $S))
    $o = Run -Scratch $S -HideoutExe $hub -WorkbenchExe $wbText -EngineInstall $eng -EngineSpec $spec
    Check 'dry run: a file with the mark but no program header fails' ($LASTEXITCODE -eq 1 -and $o -match 'is not hideout-workbench\.exe')
    $o = Run -Scratch $S -HideoutExe $hub -WorkbenchExe $wbDebug -EngineInstall $eng -EngineSpec $spec
    Check 'dry run: the lab takes a debug build of the Workbench' ($LASTEXITCODE -eq 0 -and $o -match 'ok   Workbench')
    $o = Run -Scratch $S -HideoutExe $hub -WorkbenchExe $wb -EngineInstall $eng -EngineSpec $spec
    Check 'dry run with good inputs: exit 0, all ok, writes nothing' ($LASTEXITCODE -eq 0 -and $o -match 'ok   engine' -and -not (Test-Path $S))

    # --- the On-call-only switches refuse without FOXGLOVE_APP_OK ---
    $o = Run -Scratch $S -HideoutExe $hub -WorkbenchExe $wb -EngineInstall $eng -EngineSpec $spec -Launch
    Check '-Launch without FOXGLOVE_APP_OK: BLOCKED, nothing written or started' ($LASTEXITCODE -eq 2 -and $o -match 'ON-CALL ONLY' -and -not (Test-Path $S))
    $o = Run -Scratch $S -RestartApp
    Check '-RestartApp without FOXGLOVE_APP_OK: BLOCKED' ($LASTEXITCODE -eq 2)
    $o = Run -Scratch $S -Check sent
    Check '-Check before -Prepare: BLOCKED' ($LASTEXITCODE -eq 2 -and $o -match 'run -Prepare first')

    # --- -Prepare: only into a folder it makes ---
    $taken = Join-Path $tmp 'taken'
    New-Item -ItemType Directory -Force $taken | Out-Null; Set-Content "$taken\state.json" '{}'
    $o = Run -Scratch $taken -HideoutExe $hub -WorkbenchExe $wb -EngineInstall $eng -EngineSpec $spec -Prepare
    Check '-Prepare: a folder holding files it didn''t make is refused' ($LASTEXITCODE -eq 2 -and $o -match "didn't make" -and -not (Test-Path "$taken\bin"))
    $o = Run -Scratch $taken -Down -Clean
    Check '-Down -Clean: a folder with a state.json but no marker is kept' ($LASTEXITCODE -eq 2 -and $o -match 'kept' -and (Test-Path "$taken\state.json"))

    # --- -Prepare: the scratch profile, files only ---
    $o = Run -Scratch $S -HideoutExe $hub -WorkbenchExe $wb -EngineInstall $eng -EngineSpec $spec -Prepare
    $L = Get-Layout $S
    Check '-Prepare: exit 0' ($LASTEXITCODE -eq 0 -and $o -match 'prepared')
    Check '-Prepare: hideout.exe with exactly the shipped Workbench files beside it' ((Test-Path $L.HubExe) -and ((@(Get-ChildItem "$($L.Bin)\apps\workbench" | ForEach-Object Name | Sort-Object)) -join ',') -eq 'hideout-workbench.exe,module.toml')
    Check '-Prepare: workbench.toml names the engine folder' ((Get-Content -Raw "$($L.Data)\workbench.toml") -match [regex]::Escape("engine_install = '$eng'"))
    Check '-Prepare: hello.txt, the state and the marker are written; no hub, no guard' ((Test-Path $L.Hello) -and (Test-Path $L.State) -and (Test-Path $L.Marker) -and -not (Test-Path $L.HubPid) -and -not (Test-Path $L.GuardPid))
    $st = Get-Content -Raw $L.State | ConvertFrom-Json
    $user = Join-Path $tmp 'userstore'
    $st.userStore = $user
    ($st | ConvertTo-Json -Depth 5) | Set-Content -Encoding UTF8 $L.State
    $hello0 = [IO.File]::ReadAllBytes($L.Hello)

    # --- the checks, on a hand-written store that follows the north star ---
    $id = 'a' * 32
    $sess = '0b9c6e8e-1111-4222-8333-944455556666'
    Write-Bytes "$($L.Hub)\inventory.json" '{"modules":{"hideout.workbench":{"version":"0.1.0"}}}'
    Write-Bytes "$($L.Hub)\modules\hideout.workbench\0.1.0\module.toml" "id = `"hideout.workbench`"`nname = `"Workbench`"`n"
    $index = @{ version = 1; conversations = @(@{ id = $id; title = 't'; folder = $L.Project; route = 'local'; session = $sess }); pending_forget = @() }
    ($index | ConvertTo-Json -Depth 5) | Set-Content -Encoding UTF8 "$($L.Data)\conversations.json"
    $tr = "$($L.Data)\transcripts\$id.jsonl"
    Add-Line $tr @{ dir = 'out'; kind = 'prompt'; text = 'Change it' }
    Add-Line $tr @{ dir = 'in'; kind = 'opened'; session = $sess; how = 'new'; mode = 'default' }
    Add-Line $tr @{ dir = 'in'; kind = 'update'; session = $sess; update = @{} }
    $o = Run -Scratch $S -Check sent
    Check '-Check sent: PASS on a started local conversation in the project folder' ($LASTEXITCODE -eq 0 -and $o -match 'PASS')
    Check '-Check sent: keeps the conversation and its session' ((Get-Content -Raw $L.State | ConvertFrom-Json).session -eq $sess)
    $jr = "$($L.Data)\undo\$id\journal.jsonl"
    Add-Line $jr @{ kind = 'copy'; seq = 0; tool = 't1'; path = $L.Hello; source = 'card'; before = @{ file = @{ sha256 = 'x'; size = 1 } } }
    [IO.File]::WriteAllBytes("$($L.Data)\undo\$id\0.before", $hello0)
    $o = Run -Scratch $S -Check card
    Check '-Check card: PASS with the card''s copy and hello.txt unchanged' ($LASTEXITCODE -eq 0)
    [IO.File]::WriteAllText($L.Hello, "hello from Claude`r`n")
    $o = Run -Scratch $S -Check card
    Check '-Check card: FAIL once hello.txt changed before Allow' ($LASTEXITCODE -eq 1 -and $o -match 'FAIL hello\.txt is unchanged')
    # The journal records "pending" at tool start (it may race the write; the byte comparison proves it): that passes too; "diff" is made after the write and fails.
    $jp = Get-Content -Raw $jr
    [IO.File]::WriteAllBytes($L.Hello, $hello0)
    foreach ($src in 'pending', 'diff') {
        Set-Content -Encoding UTF8 $jr ($jp -replace '"source":\s*"card"', "`"source`":`"$src`"")
        $o = Run -Scratch $S -Check card
        if ($src -eq 'pending') { Check '-Check card: PASS with a copy whose source is pending' ($LASTEXITCODE -eq 0) }
        else { Check '-Check card: FAIL with a copy whose source is diff' ($LASTEXITCODE -eq 1 -and $o -match 'FAIL') }
    }
    Set-Content -Encoding UTF8 $jr $jp
    [IO.File]::WriteAllText($L.Hello, "hello from Claude`r`n")
    Add-Line $jr @{ kind = 'after'; seq = 0; after = @{} }
    $o = Run -Scratch $S -Check allowed
    Check '-Check allowed: PASS' ($LASTEXITCODE -eq 0)
    $o = Run -Scratch $S -Check undone
    Check '-Check undone: FAIL while the edit is still there' ($LASTEXITCODE -eq 1)
    [IO.File]::WriteAllBytes($L.Hello, $hello0)
    Add-Line $jr @{ kind = 'undo'; tool = 't1'; kept = $true }
    Add-Line $tr @{ dir = 'out'; kind = 'undo'; tool = 't1'; path = $L.Hello }
    $o = Run -Scratch $S -Check undone
    Check '-Check undone: PASS' ($LASTEXITCODE -eq 0)
    Add-Line $tr @{ dir = 'out'; kind = 'note'; text = 'Note from Hideout' }
    Add-Line $tr @{ dir = 'out'; kind = 'prompt'; text = 'What does it say?' }
    Add-Line $tr @{ dir = 'in'; kind = 'opened'; session = $sess; how = 'resume'; mode = 'default' }
    $o = Run -Scratch $S -Check resumed
    Check '-Check resumed: FAIL before the reply ends' ($LASTEXITCODE -eq 1 -and $o -match 'FAIL the message after the restart')
    Add-Line $tr @{ dir = 'in'; kind = 'turn_end'; stop = 'end_turn' }
    $o = Run -Scratch $S -Check resumed
    Check '-Check resumed: PASS' ($LASTEXITCODE -eq 0)
    New-Item -ItemType Directory -Force "$user\transcripts" | Out-Null
    Set-Content "$user\transcripts\$id.jsonl" '{}'
    $o = Run -Scratch $S -Check resumed
    Check "-Check: FAIL when the user's own folder knows the lab's conversation" ($LASTEXITCODE -eq 1 -and $o -match "FAIL the user's own Workbench folder")
    Remove-Item -Recurse -Force $user
    $st = Get-Content -Raw $L.State | ConvertFrom-Json
    $st.userStore = $null; $st.userStoreNote = 'test: no share'
    ($st | ConvertTo-Json -Depth 5) | Set-Content -Encoding UTF8 $L.State
    $o = Run -Scratch $S -Check resumed
    Check "-Check: the user-store row says skipped (not ok) when the real folder can't be read" ($LASTEXITCODE -eq 0 -and $o -match "skip the user's own Workbench folder was not read: test: no share")
    $st.userStore = $user
    ($st | ConvertTo-Json -Depth 5) | Set-Content -Encoding UTF8 $L.State
    $proj = "$($L.Data)\engine\claude-agent\projects\$(Get-ProjectKey $L.Project)"
    Write-Bytes "$proj\$sess.jsonl" '{}'
    @{ version = 1; conversations = @(); pending_forget = @() } | ConvertTo-Json | Set-Content -Encoding UTF8 "$($L.Data)\conversations.json"
    Remove-Item -Force $tr; Remove-Item -Recurse -Force "$($L.Data)\undo\$id"
    $o = Run -Scratch $S -Check deleted
    Check "-Check deleted: FAIL while Claude's copy is still there" ($LASTEXITCODE -eq 1 -and $o -match "FAIL Claude's copy is gone")
    Remove-Item -Recurse -Force (Split-Path -Parent $proj) -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force "$($L.Data)\engine\claude-agent\projects" | Out-Null
    $o = Run -Scratch $S -Check deleted
    Check '-Check deleted: PASS once everything of it is gone and hello.txt stays' ($LASTEXITCODE -eq 0)
    Check 'the checks keep a report in the scratch' ((Get-Content -Raw $L.Report) -match '-Check deleted : PASS')

    # --- -Down with no lab hub: nothing to quit; -Clean takes the scratch away ---
    $o = Run -Scratch $S -Down -Clean
    Check '-Down -Clean with nothing running: exit 0, the scratch folder is gone' ($LASTEXITCODE -eq 0 -and -not (Test-Path $S))
}
finally {
    if ($null -ne $savedOk) { $env:FOXGLOVE_APP_OK = $savedOk }
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($fails) { Write-Host "$fails FAILED"; exit 1 }
Write-Host 'all passed'
