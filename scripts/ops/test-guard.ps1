# MIT. The test-harness guard (#1855): tests never reach a real host. Dot-source it.
# A test script sets FOXGLOVE_TEST_MODE=1 before it runs a script that can download. Under test mode
# the script under test refuses (exit 2, one plain line) every host that is not a fake, whatever else
# it checks (a root confinement that was removed by a mutation changes nothing here), and a "fake"
# download is a downloader script in the test's own scratch folder (FOXGLOVE_TEST_DOWNLOADER), never a connection.
# How to write a test that passes: set test mode, give the script a fake host (fake.test or a loopback name)
# and a fake downloader file under <repo>\target\test-scratch, or use -ArchiveFile / a stub exe.

function Test-NetworkTestMode { $env:FOXGLOVE_TEST_MODE -eq '1' }

# A fake host: fake.test, anything under .fake.test, or this PC's loopback. Nothing else, ever.
function Test-FakeHost([string]$H) {
    $h = $H.ToLowerInvariant().Trim('[', ']')
    ($h -eq 'fake.test') -or $h.EndsWith('.fake.test') -or ($h -eq 'localhost') -or ($h -eq '127.0.0.1') -or ($h -eq '::1')
}

function Test-UnderScratch([string]$Path, [string]$ScratchTop) {
    if (-not $Path) { return $false }
    [IO.Path]::GetFullPath($Path).StartsWith($ScratchTop, [StringComparison]::OrdinalIgnoreCase)
}

# Returns the plain refusal line for a download address in test mode, or $null when it is a fake the test can serve.
function Get-TestNetworkRefusal([string]$Url, [string]$ScratchTop) {
    try { $h = ([Uri]$Url).Host } catch { return "test mode: $Url is not an address; tests never reach a real host" }
    if (-not (Test-FakeHost $h)) { return "test mode: host $h is not a fake; tests never reach a real host (nothing was sent)" }
    if (-not (Test-UnderScratch $env:FOXGLOVE_TEST_DOWNLOADER $ScratchTop)) { return "test mode: no fake downloader under the test's scratch folder (FOXGLOVE_TEST_DOWNLOADER); nothing was sent" }
    $null
}
