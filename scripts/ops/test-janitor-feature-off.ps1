# MIT. Window-free tests for the janitor's weekly 'hub: build without lab switches' run and its from-review
# issue (#1831). Invoke-Bounded is replaced by a recorder: no cargo, no gh, no git runs.
#   powershell -File scripts\ops\test-janitor-feature-off.ps1
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$fails = 0
function Check([string]$name, $cond) { if ($cond) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:fails++ } }
. (Join-Path $here 'weekly-repo-janitor.ps1') -Repo $here

$script:calls = @()
$script:stage = @{ Code = 0; Out = ''; Err = '' }
$script:listOut = ''
function Invoke-Bounded {
    param([string]$File, [string[]]$Arguments = @(), [int]$TimeoutSec = 60, [string]$WorkDir)
    $script:calls += , @($File, ($Arguments -join ' '))
    if ($File -eq 'powershell.exe') { return $script:stage }
    if ($File -eq 'git') { return @{ Code = 0; Out = 'abc1234'; Err = '' } }
    if ($File -eq 'gh' -and $Arguments[1] -eq 'list') { return @{ Code = 0; Out = $script:listOut; Err = '' } }
    @{ Code = 0; Out = 'https://github.com/BanditF/foxglove/issues/9999'; Err = '' }
}
function Created { @($script:calls | Where-Object { $_[0] -eq 'gh' -and $_[1] -like 'issue create*' } | ForEach-Object { $_[1] }) }

$r = Invoke-FeatureOffCheck
Check 'pass: ok, no issue filed' ($r.Status -eq 'ok' -and (Created).Count -eq 0)
Check 'the stage script is the one run' (@($script:calls | Where-Object { $_[0] -eq 'powershell.exe' } | ForEach-Object { $_[1] })[0] -match 'hub-feature-off\.ps1')

$script:calls = @(); $script:stage = @{ Code = 101; Out = "error: test failed`nlab_pipe"; Err = '' }
$r = Invoke-FeatureOffCheck
Check 'fail: status failed' ($r.Status -eq 'failed')
Check 'fail: exactly one issue created' ((Created).Count -eq 1)
$args1 = @(Created)[0]
Check 'fail: labelled from-review' ($args1 -match '--label from-review')
Check 'fail: body has the output tail and the head' ($args1 -match 'lab_pipe' -and $args1 -match 'abc1234' -and $args1 -match 'exit code 101')
Check 'fail: issue url reported' ($r.Issue -match 'issues/9999')

$script:calls = @(); $script:listOut = $script:FeatureOffTitle
$r = Invoke-FeatureOffCheck
Check 'fail with an open issue: no second issue' ($r.Status -eq 'failed' -and (Created).Count -eq 0 -and $r.Issue -match 'already')

$script:calls = @(); $script:listOut = ''; $script:stage = @{ Code = -1; Out = ''; Err = 'timeout' }
$null = Invoke-FeatureOffCheck
Check 'timeout is a failure and says so' (@(Created)[0] -match 'timed out')

$card = Format-Scorecard -Stale @() -Worktrees @() -Sizes @() -Ignored @() -FeatureOff @{ Status = 'failed'; Seconds = 12; Issue = 'x' }
Check 'scorecard carries the section' ($card -match 'Hub build without lab switches' -and $card -match 'failed in 12 s')
Check 'scorecard without it is unchanged' ((Format-Scorecard -Stale @() -Worktrees @() -Sizes @() -Ignored @()) -notmatch 'lab switches')

if ($fails) { Write-Host "$fails FAILED"; exit 1 }
Write-Host 'all ok'
