# Shared helpers for the 50-app productization scripts (dot-source from scripts/*.ps1).
# Compatible with Windows PowerShell 5.1 and PowerShell 7+.

Set-StrictMode -Version Latest

# scripts/lib/validation.ps1 -> scripts -> 50-app
$script:TritAppRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)

function Invoke-CargoStep {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        [Parameter(Mandatory = $true)][string]$WorkingDirectory
    )
    Write-Host ("==> {0}: cargo {1}" -f $Name, ($Arguments -join " "))
    Push-Location -LiteralPath $WorkingDirectory
    try {
        & cargo @Arguments
        $code = $LASTEXITCODE
    } finally {
        Pop-Location
    }
    if ($code -ne 0) {
        throw ("{0} failed (cargo exit code {1})" -f $Name, $code)
    }
}

function Get-TritTargetDir {
    param([Parameter(Mandatory = $true)][string]$AppRoot)
    Push-Location -LiteralPath $AppRoot
    try {
        $raw = & cargo metadata --format-version 1 --no-deps --offline 2>$null
        if ($LASTEXITCODE -ne 0 -or -not $raw) {
            $raw = & cargo metadata --format-version 1 --no-deps
        }
        if ($LASTEXITCODE -ne 0 -or -not $raw) {
            throw "cargo metadata failed; cannot locate the target directory"
        }
        $meta = ($raw -join "`n") | ConvertFrom-Json
        return [string]$meta.target_directory
    } finally {
        Pop-Location
    }
}

function Build-TritWindow {
    param(
        [Parameter(Mandatory = $true)][string]$AppRoot,
        [ValidateSet("debug", "release")][string]$Profile = "debug"
    )
    $cargoArgs = @("build", "-p", "trit-window", "--bin", "trit-window")
    if ($Profile -eq "release") {
        $cargoArgs += "--release"
    }
    Invoke-CargoStep -Name ("build ({0})" -f $Profile) -Arguments $cargoArgs -WorkingDirectory $AppRoot
    $targetDir = Get-TritTargetDir -AppRoot $AppRoot
    $exe = Join-Path (Join-Path $targetDir $Profile) "trit-window.exe"
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw "binary not found after build: $exe"
    }
    return $exe
}

# Runs trit-window.exe for `Frames` frames with the validation environment
# (TRIT_WINDOW_FRAMES, TRIT_WINDOW_IGNORE_FOCUS=1, isolated TRIT_WINDOW_DATA_DIR),
# redirects stdout/stderr to temp files and enforces a timeout.
function Invoke-TritWindowFrames {
    param(
        [Parameter(Mandatory = $true)][string]$Exe,
        [Parameter(Mandatory = $true)][int]$Frames,
        [int]$TimeoutSeconds = 180,
        [string]$DataDir = ""
    )
    $ownsDataDir = $false
    if (-not $DataDir) {
        $DataDir = Join-Path ([System.IO.Path]::GetTempPath()) ("trit-window-run-{0}-{1}" -f $PID, [System.Guid]::NewGuid().ToString("N"))
        $ownsDataDir = $true
    }
    New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
    $stamp = "{0}-{1}" -f $PID, [System.Guid]::NewGuid().ToString("N")
    $tempRoot = [System.IO.Path]::GetTempPath()
    $outFile = Join-Path $tempRoot ("trit-window-{0}.out.log" -f $stamp)
    $errFile = Join-Path $tempRoot ("trit-window-{0}.err.log" -f $stamp)

    $saved = @{
        TRIT_WINDOW_FRAMES       = $env:TRIT_WINDOW_FRAMES
        TRIT_WINDOW_IGNORE_FOCUS = $env:TRIT_WINDOW_IGNORE_FOCUS
        TRIT_WINDOW_DATA_DIR     = $env:TRIT_WINDOW_DATA_DIR
    }
    $env:TRIT_WINDOW_FRAMES = [string]$Frames
    $env:TRIT_WINDOW_IGNORE_FOCUS = "1"
    $env:TRIT_WINDOW_DATA_DIR = $DataDir
    $process = $null
    try {
        $process = Start-Process -FilePath $Exe -WorkingDirectory $script:TritAppRoot -PassThru `
            -RedirectStandardOutput $outFile -RedirectStandardError $errFile
        # Windows PowerShell 5.1 quirk: cache the handle now, otherwise ExitCode
        # stays $null after the process has exited.
        $null = $process.Handle
        $exited = $process.WaitForExit($TimeoutSeconds * 1000)
        if (-not $exited) {
            try { $process.Kill() } catch { }
            try { [void]$process.WaitForExit(5000) } catch { }
            throw ("trit-window did not exit within {0}s (frames={1})" -f $TimeoutSeconds, $Frames)
        }
        $exitCode = $process.ExitCode
        if ($null -eq $exitCode) {
            throw ("could not read the trit-window exit code (frames={0})" -f $Frames)
        }
        $stdout = if (Test-Path -LiteralPath $outFile) { [System.IO.File]::ReadAllText($outFile) } else { "" }
        $stderr = if (Test-Path -LiteralPath $errFile) { [System.IO.File]::ReadAllText($errFile) } else { "" }
        return [pscustomobject]@{
            Frames      = $Frames
            ExitCode    = $exitCode
            Stdout      = $stdout
            Stderr      = $stderr
            DataDir     = $DataDir
            OwnsDataDir = $ownsDataDir
        }
    } finally {
        foreach ($key in $saved.Keys) {
            if ($null -eq $saved[$key]) {
                Remove-Item -Path ("Env:" + $key) -ErrorAction SilentlyContinue
            } else {
                Set-Item -Path ("Env:" + $key) -Value $saved[$key]
            }
        }
        Remove-Item -Force -ErrorAction SilentlyContinue -LiteralPath $outFile, $errFile
    }
}

# Removes the isolated data directory (logs, running.marker, autosave.txt) of a run.
function Remove-TritRun {
    param($Run)
    if ($null -eq $Run) { return }
    if ($Run.OwnsDataDir -and $Run.DataDir -and (Test-Path -LiteralPath $Run.DataDir)) {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue -LiteralPath $Run.DataDir
    }
}

# Last lines of the newest session log inside a run's data directory (for failure reports).
function Get-TritSessionLogTail {
    param(
        [Parameter(Mandatory = $true)][string]$DataDir,
        [int]$Tail = 25
    )
    $logs = Join-Path $DataDir "logs"
    if (-not (Test-Path -LiteralPath $logs)) { return "" }
    $file = Get-ChildItem -LiteralPath $logs -Filter "session-*.log" -File -ErrorAction SilentlyContinue |
        Sort-Object Name -Descending | Select-Object -First 1
    if ($null -eq $file) { return "" }
    $lines = [System.IO.File]::ReadAllLines($file.FullName)
    if ($lines.Count -eq 0) { return "" }
    $start = [Math]::Max(0, $lines.Count - $Tail)
    return (($lines[$start..($lines.Count - 1)]) -join "`n")
}

# Parses the app's `VALIDATION key=value ...` stdout line into a hashtable
# (the raw line is kept under the "_line" key). Returns $null when absent.
function Get-ValidationSummary {
    param([Parameter(Mandatory = $true)][AllowEmptyString()][string]$Stdout)
    $line = ($Stdout -split "`r?`n" | Where-Object { $_ -match '^VALIDATION\s' } | Select-Object -Last 1)
    if (-not $line) { return $null }
    $fields = @{}
    foreach ($match in [regex]::Matches($line, '([A-Za-z_]+)=([^\s]+)')) {
        $fields[$match.Groups[1].Value] = $match.Groups[2].Value
    }
    $fields["_line"] = $line
    return $fields
}

# Validates a validation run: exit code 0, VALIDATION line present with
# frames==submitted==ExpectedFrames, failures=0 and resize_seen=true.
function Assert-ValidationOutput {
    param(
        [AllowEmptyString()][string]$Stdout = "",
        [AllowEmptyString()][string]$Stderr = "",
        [Parameter(Mandatory = $true)][int]$ExitCode,
        [Parameter(Mandatory = $true)][int]$ExpectedFrames
    )
    if ($ExitCode -ne 0) {
        throw ("trit-window exited with code {0}`nSTDERR:`n{1}" -f $ExitCode, $Stderr)
    }
    $summary = Get-ValidationSummary -Stdout $Stdout
    if ($null -eq $summary) {
        throw ("VALIDATION line not found in stdout.`nSTDOUT:`n{0}`nSTDERR:`n{1}" -f $Stdout, $Stderr)
    }
    $errors = New-Object System.Collections.Generic.List[string]
    $framesValue = if ($summary.ContainsKey("frames")) { $summary["frames"] } else { "missing" }
    if ($framesValue -ne [string]$ExpectedFrames) { $errors.Add(("frames={0} (expected {1})" -f $framesValue, $ExpectedFrames)) }
    $submittedValue = if ($summary.ContainsKey("submitted")) { $summary["submitted"] } else { "missing" }
    if ($submittedValue -ne [string]$ExpectedFrames) { $errors.Add(("submitted={0} (expected {1})" -f $submittedValue, $ExpectedFrames)) }
    $failuresValue = if ($summary.ContainsKey("failures")) { $summary["failures"] } else { "missing" }
    if ($failuresValue -ne "0") { $errors.Add(("failures={0} (expected 0)" -f $failuresValue)) }
    $resizeValue = if ($summary.ContainsKey("resize_seen")) { $summary["resize_seen"] } else { "missing" }
    if ($resizeValue -ne "true") { $errors.Add(("resize_seen={0} (expected true)" -f $resizeValue)) }
    if ($errors.Count -gt 0) {
        throw ("VALIDATION check failed: {0}`nLINE: {1}`nSTDERR:`n{2}" -f ($errors -join "; "), $summary["_line"], $Stderr)
    }
    return $summary
}
