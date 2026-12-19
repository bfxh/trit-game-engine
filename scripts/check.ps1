# Productization gate for 50-app/trit-window:
#   cargo fmt --check, cargo clippy -D warnings, cargo test, and the 120-frame
#   window validation (TRIT_WINDOW_FRAMES=120, TRIT_WINDOW_IGNORE_FOCUS=1).
#
# Dependencies are fetched from the public GitHub repositories pinned in
# trit-window/Cargo.toml (bfxh/LSSMJ and bfxh/trit-engine); no local sibling
# checkouts are required. Set CARGO_NET_GIT_FETCH_WITH_CLI=true if your global
# git config rewrites https://github.com to SSH.
#
# Exits non-zero on any failure. The validation run uses an isolated temporary
# data directory (TRIT_WINDOW_DATA_DIR) that is removed before exit, so no
# logs/, running.marker or autosave.txt are left in the repository.
#
# Usage:  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\check.ps1
[CmdletBinding()]
param(
    [int]$Frames = 120,
    [int]$TimeoutSeconds = 180
)

$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "lib\validation.ps1")

$appRoot = Split-Path -Parent $PSScriptRoot
$run = $null
try {
    # Format only this workspace's packages: `cargo fmt --all` also follows
    # local path dependencies (30-engine + LSSMJ) and exceeds the Windows
    # rustfmt command-line length limit.
    Invoke-CargoStep -Name "fmt" -Arguments @("fmt", "-p", "trit-window", "-p", "trit-cook-lssmj", "--", "--check") -WorkingDirectory $appRoot
    Invoke-CargoStep -Name "clippy" -Arguments @("clippy", "--workspace", "--all-targets", "--", "-D", "warnings") -WorkingDirectory $appRoot
    Invoke-CargoStep -Name "test" -Arguments @("test", "--workspace") -WorkingDirectory $appRoot

    $exe = Build-TritWindow -AppRoot $appRoot -Profile "debug"
    Write-Host ("==> window validation: {0} frames (timeout {1}s)" -f $Frames, $TimeoutSeconds)
    $run = Invoke-TritWindowFrames -Exe $exe -Frames $Frames -TimeoutSeconds $TimeoutSeconds
    try {
        $summary = Assert-ValidationOutput -Stdout $run.Stdout -Stderr $run.Stderr -ExitCode $run.ExitCode -ExpectedFrames $Frames
    } catch {
        $tail = ""
        try { $tail = Get-TritSessionLogTail -DataDir $run.DataDir -Tail 25 } catch { }
        if ($tail) {
            Write-Host "--- session log tail ---"
            Write-Host $tail
        }
        throw
    }
    Write-Host ("PASS check: fmt + clippy + test + {0}-frame window validation" -f $Frames)
    Write-Host ("  {0}" -f $summary["_line"])
    exit 0
} catch {
    Write-Host ("FAIL check: {0}" -f $_.Exception.Message)
    exit 1
} finally {
    Remove-TritRun -Run $run
}
