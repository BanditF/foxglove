# Safe deletes for scripts\clean-worktrees.ps1 (dot-sourced; tests in test_clean_worktrees.py).
# Windows PowerShell 5.1's Remove-Item -Recurse can follow a junction or symlink inside a tree and
# delete what it points at. `rd /s /q` on the \\?\ form (no 260-character limit) removes a link as
# a link and never enters it, so every recursive delete here goes through it.

# True when $path, once resolved, is strictly inside $root: not $root itself, not outside it, no
# `..` left, never a drive root. Both are plain absolute paths.
function Test-StrictlyUnder([string]$path, [string]$root) {
    if (-not $path -or -not $root) { return $false }
    try {
        $p = [IO.Path]::GetFullPath($path).TrimEnd('\')
        $r = [IO.Path]::GetFullPath($root).TrimEnd('\')
    } catch { return $false }
    if ($p -match '^[A-Za-z]:$' -or $r -match '^[A-Za-z]:$') { return $false }
    if (($p -split '\\') -contains '..') { return $false }
    $p.Length -gt $r.Length + 1 -and $p.StartsWith($r + '\', [StringComparison]::OrdinalIgnoreCase)
}

# Deletes the folder $path and everything in it without following any link in it. Only a path
# strictly under $root (see above); anything else is refused. True when it is gone.
function Remove-TreeNoFollow([string]$path, [string]$root) {
    if (-not (Test-StrictlyUnder $path $root)) { Write-Warning "refusing to delete $path (not under $root)"; return $false }
    $full = [IO.Path]::GetFullPath($path).TrimEnd('\')
    if (-not (Test-Path -LiteralPath "\\?\$full")) { return $true }
    Start-Process -FilePath "$env:ComSpec" -ArgumentList "/d /c rd /s /q `"\\?\$full`"" -WindowStyle Hidden -Wait
    -not (Test-Path -LiteralPath "\\?\$full")
}
