# MIT. The hub built without the `lab-switches` feature, the way the installer builds it
# (scripts/build-hideout-installer.ps1): every crate that has the feature must compile warning-free and
# pass its tests that way, and no crate in the hub's graph may have the feature on. Tests that need a
# switch are gated on the feature; none may reach the user's own hub folder (they name their folder with
# HubPaths::in_folder, never through HIDEOUT_CONFIG_DIR, which this build ignores).
# Run by scripts/check.ps1 only when scripts/feature_off_filter.py says the diff touches gated code, and
# every week by scripts/ops/weekly-repo-janitor.ps1 (#1831). Exit code 0 = ok.
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $off = '-p', 'hideout', '-p', 'hideout-registry', '-p', 'hideout-router', '-p', 'hideout-services', '-p', 'hideout-shell', '-p', 'hideout-supervisor', '--no-default-features'
    cargo clippy @off --all-targets -- -D warnings
    if (!$LASTEXITCODE) { cargo test -q @off --lib --bins --tests }
    if (!$LASTEXITCODE) {
        foreach ($c in 'hideout-registry', 'hideout-router', 'hideout-shell', 'hideout-supervisor', 'hideout-services') {
            $t = @(cargo tree --locked --offline -p hideout --no-default-features -e features -i $c)
            if ($LASTEXITCODE) { Write-Host "cargo tree -i $c failed"; break }
            if ($t -match 'feature "lab-switches"') { Write-Host "$c has lab-switches on in the installed hub's build"; $global:LASTEXITCODE = 1; break }
        }
    }
    $code = [int]$LASTEXITCODE
} finally { Pop-Location }
exit $code
