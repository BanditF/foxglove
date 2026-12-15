# MIT. The test-harness guard (#1855): tests never reach a real host. Dot-source it.
# A test script sets FOXGLOVE_TEST_MODE=1 (any non-empty value counts: fail closed) before it runs a script that can download. Under test mode
# the script under test refuses (exit 2, one plain line) every host that is not a fake, whatever else
# it checks (a root confinement that was removed by a mutation changes nothing here), and a "fake"
# download is a downloader script in the test's own scratch folder (FOXGLOVE_TEST_DOWNLOADER), never a connection.
# How to write a test that passes: set test mode, give the script a fake host (fake.test or a loopback name)
# and a fake downloader file under <repo>\target\test-scratch, or use -ArchiveFile / a stub exe.

function Test-NetworkTestMode { -not [string]::IsNullOrEmpty($env:FOXGLOVE_TEST_MODE) }

# A fake host: fake.test, anything under .fake.test, or this PC's loopback (an IP literal is judged by its parsed value,
# so [::1] and the host name [Uri] gives for it both count). Nothing else, ever.
function Test-FakeHost([string]$H) {
    $h = $H.ToLowerInvariant().Trim('[', ']')
    if (($h -eq 'fake.test') -or $h.EndsWith('.fake.test') -or ($h -eq 'localhost')) { return $true }
    $ip = $null
    if ([Net.IPAddress]::TryParse($h, [ref]$ip)) { return [Net.IPAddress]::IsLoopback($ip) }
    $false
}

# A path under the test's scratch folder: rooted, no `..`, and no link or junction on the way down from the scratch folder.
function Test-UnderScratch([string]$Path, [string]$ScratchTop) {
    if (-not $Path -or -not [IO.Path]::IsPathRooted($Path)) { return $false }
    $full = [IO.Path]::GetFullPath($Path)
    if (-not $full.StartsWith($ScratchTop, [StringComparison]::OrdinalIgnoreCase)) { return $false }
    $p = $full
    while ($p.Length -gt $ScratchTop.TrimEnd('\').Length) {
        if (Test-Path -LiteralPath $p) { if ((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false } }
        $p = Split-Path -Parent $p
        if (-not $p) { break }
    }
    $true
}

# The fake downloader: a rooted .ps1 file that exists, under scratch (never a bare command name).
function Test-ScratchScript([string]$Path, [string]$ScratchTop) {
    (Test-UnderScratch $Path $ScratchTop) -and ([IO.Path]::GetExtension($Path) -ieq '.ps1') -and (Test-Path -LiteralPath $Path -PathType Leaf)
}

# Returns the plain refusal line for a download address in test mode, or $null when it is a fake the test can serve.
function Get-TestNetworkRefusal([string]$Url, [string]$ScratchTop) {
    try { $h = ([Uri]$Url).Host } catch { return "test mode: $Url is not an address; tests never reach a real host" }
    if (-not (Test-FakeHost $h)) { return "test mode: host $h is not a fake; tests never reach a real host (nothing was sent)" }
    if (-not (Test-ScratchScript $env:FOXGLOVE_TEST_DOWNLOADER $ScratchTop)) { return "test mode: no fake downloader under the test's scratch folder (FOXGLOVE_TEST_DOWNLOADER); nothing was sent" }
    $null
}
