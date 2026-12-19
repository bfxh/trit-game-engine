# Performance budget for 50-app/trit-window.
# Runs the 120- and 300-frame window validations, parses `elapsed_ms` and
# `submitted` from the app's VALIDATION line, computes avg_frame_ms =
# elapsed_ms / submitted and fails (non-zero) when any run exceeds -MaxFrameMs.
# The JSON report + summary are written to perf-report.json (50-app root).
#
# Usage:  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\perf-budget.ps1 [-MaxFrameMs 25]
[CmdletBinding()]
param(
    [double]$MaxFrameMs = 25,
    [int[]]$FrameCounts = @(120, 300),
    [int]$TimeoutSeconds = 180,
    [string]$ReportPath = "",
    [ValidateSet("debug", "release")][string]$Profile = "debug"
)

$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "lib\validation.ps1")

$appRoot = Split-Path -Parent $PSScriptRoot
if (-not $ReportPath) { $ReportPath = Join-Path $appRoot "perf-report.json" }
$run = $null
try {
    if ($MaxFrameMs -le 0) { throw "-MaxFrameMs must be positive (got $MaxFrameMs)" }
    $exe = Build-TritWindow -AppRoot $appRoot -Profile $Profile

    $results = New-Object System.Collections.Generic.List[object]
    $allPassed = $true
    foreach ($frames in $FrameCounts) {
        if ($frames -le 0) { throw "frame count must be positive (got $frames)" }
        Write-Host ("==> perf run: {0} frames, budget {1} ms/frame ({2})" -f $frames, $MaxFrameMs, $Profile)
        $run = Invoke-TritWindowFrames -Exe $exe -Frames $frames -TimeoutSeconds $TimeoutSeconds
        try {
            $summary = Assert-ValidationOutput -Stdout $run.Stdout -Stderr $run.Stderr -ExitCode $run.ExitCode -ExpectedFrames $frames
        } catch {
            $tail = ""
            try { $tail = Get-TritSessionLogTail -DataDir $run.DataDir -Tail 25 } catch { }
            if ($tail) {
                Write-Host "--- session log tail ---"
                Write-Host $tail
            }
            throw
        }
        $elapsedMs = [double]$summary["elapsed_ms"]
        $submitted = [double]$summary["submitted"]
        if ($submitted -le 0) { throw "submitted=$submitted is not positive" }
        if ($elapsedMs -le 0) { throw "elapsed_ms=$elapsedMs is not positive" }
        $avgFrameMs = [Math]::Round($elapsedMs / $submitted, 3)
        $withinBudget = $avgFrameMs -le $MaxFrameMs
        if (-not $withinBudget) { $allPassed = $false }
        $results.Add([ordered]@{
            frames          = [int]$frames
            submitted       = [int]$summary["submitted"]
            failures        = [int]$summary["failures"]
            elapsed_ms      = $elapsedMs
            avg_frame_ms    = $avgFrameMs
            budget_ms       = $MaxFrameMs
            within_budget   = $withinBudget
            resize_seen     = ($summary["resize_seen"] -eq "true")
            final_size      = $summary["final_size"]
            validation_line = $summary["_line"]
        })
        Write-Host ("  frames={0} elapsed_ms={1} submitted={2} avg_frame_ms={3} budget_ms={4} within_budget={5}" -f $frames, $elapsedMs, $summary["submitted"], $avgFrameMs, $MaxFrameMs, $withinBudget)
        Remove-TritRun -Run $run
        $run = $null
    }

    $report = [ordered]@{
        schema              = "trit-window-perf-report/1"
        generated_utc       = [DateTime]::UtcNow.ToString("yyyy-MM-ddTHH:mm:ssZ")
        exe                 = $exe
        profile             = $Profile
        budget_ms_per_frame = $MaxFrameMs
        metric              = "avg_frame_ms = elapsed_ms / submitted, parsed from the VALIDATION stdout line (includes first-frame/window-startup cost)"
        within_budget       = $allPassed
        runs                = @($results.ToArray())
    }
    $json = $report | ConvertTo-Json -Depth 6
    $reportDir = Split-Path -Parent $ReportPath
    if ($reportDir -and -not (Test-Path -LiteralPath $reportDir)) {
        New-Item -ItemType Directory -Force -Path $reportDir | Out-Null
    }
    [System.IO.File]::WriteAllText($ReportPath, ($json + "`n"), (New-Object System.Text.UTF8Encoding($false)))
    Write-Host ("perf report: {0}" -f $ReportPath)

    if (-not $allPassed) {
        Write-Host ("FAIL perf budget: at least one run exceeded {0} ms/frame" -f $MaxFrameMs)
        exit 1
    }
    Write-Host ("PASS perf budget: all runs <= {0} ms/frame" -f $MaxFrameMs)
    exit 0
} catch {
    Write-Host ("FAIL perf-budget: {0}" -f $_.Exception.Message)
    exit 1
} finally {
    Remove-TritRun -Run $run
}
