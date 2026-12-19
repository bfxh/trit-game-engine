# Release packaging for 50-app/trit-window.
# Builds the release binary and assembles a portable package at:
#   50-app/dist/trit-window-<ver>-windows-x64/
#     trit-window.exe
#     assets/**     runtime assets (caches such as *.tmp / *.cache / target / .git skipped)
#     README.md
#     logs/         empty directory for runtime session logs
#     SHA256SUMS    "<sha256>  <relative/path>" for every packaged file
#
# Only 50-app/dist (and the package folder inside it) is written; no other
# existing directory is modified. No signing, installer, upload or updater.
#
# Usage:  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1 [-Version 0.1.0]
[CmdletBinding()]
param(
    [string]$Version = ""
)

$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "lib\validation.ps1")

$appRoot = Split-Path -Parent $PSScriptRoot

# Read <ver> from the [package] section of trit-window/Cargo.toml unless overridden.
if (-not $Version) {
    $manifestPath = Join-Path $appRoot "trit-window\Cargo.toml"
    $inPackage = $false
    foreach ($line in [System.IO.File]::ReadAllLines($manifestPath)) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[([^\]]+)\]$') {
            $inPackage = ($Matches[1] -eq "package")
            continue
        }
        if ($inPackage -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            $Version = $Matches[1]
            break
        }
    }
}
if (-not $Version) { throw "could not determine package version (pass -Version)" }

$distRoot = Join-Path $appRoot "dist"
$packageName = "trit-window-$Version-windows-x64"
$packageDir = Join-Path $distRoot $packageName

$exe = Build-TritWindow -AppRoot $appRoot -Profile "release"

# Recreate only this package folder; other artifacts under dist/ are left alone.
if (Test-Path -LiteralPath $packageDir) {
    Remove-Item -Recurse -Force -LiteralPath $packageDir
}
New-Item -ItemType Directory -Force -Path $packageDir | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $packageDir "logs") | Out-Null

Copy-Item -LiteralPath $exe -Destination (Join-Path $packageDir "trit-window.exe") -Force
Copy-Item -LiteralPath (Join-Path $appRoot "README.md") -Destination (Join-Path $packageDir "README.md") -Force

# Copy assets/** recursively, skipping build/editor caches and non-runtime files.
$excludedDirs = @("target", ".git", "node_modules", "__pycache__", "cache", ".cache")
$excludedFiles = @("*.tmp", "*.cache", "*.log", "Thumbs.db", "desktop.ini")
function Copy-AssetTree {
    param(
        [Parameter(Mandatory = $true)][string]$Source,
        [Parameter(Mandatory = $true)][string]$Destination
    )
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    foreach ($file in Get-ChildItem -LiteralPath $Source -File -Force) {
        $skip = $false
        foreach ($pattern in $excludedFiles) {
            if ($file.Name -like $pattern) { $skip = $true; break }
        }
        if ($skip) {
            Write-Host ("  skipped cache file: {0}" -f $file.Name)
            continue
        }
        Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $Destination $file.Name) -Force
    }
    foreach ($dir in Get-ChildItem -LiteralPath $Source -Directory -Force) {
        if ($excludedDirs -contains $dir.Name.ToLowerInvariant()) {
            Write-Host ("  skipped cache dir: {0}" -f $dir.Name)
            continue
        }
        Copy-AssetTree -Source $dir.FullName -Destination (Join-Path $Destination $dir.Name)
    }
}
Copy-AssetTree -Source (Join-Path $appRoot "assets") -Destination (Join-Path $packageDir "assets")

# SHA256SUMS over every packaged file except SHA256SUMS itself (LF line endings, no BOM).
$sumsPath = Join-Path $packageDir "SHA256SUMS"
$sumLines = New-Object System.Collections.Generic.List[string]
$packagedFiles = Get-ChildItem -LiteralPath $packageDir -Recurse -File -Force |
    Where-Object { $_.FullName -ne $sumsPath } |
    Sort-Object FullName
foreach ($file in $packagedFiles) {
    $relative = $file.FullName.Substring($packageDir.Length).TrimStart('\', '/').Replace('\', '/')
    $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $sumLines.Add(("{0}  {1}" -f $hash, $relative))
}
[System.IO.File]::WriteAllText($sumsPath, (($sumLines -join "`n") + "`n"), (New-Object System.Text.UTF8Encoding($false)))

$totalBytes = (Get-ChildItem -LiteralPath $packageDir -Recurse -File -Force | Measure-Object -Property Length -Sum).Sum
$logEntries = @(Get-ChildItem -LiteralPath (Join-Path $packageDir "logs") -Force)
if ($logEntries.Count -ne 0) { throw "logs/ in the package must stay empty" }

Write-Host ("package: {0}" -f $packageDir)
Write-Host ("version: {0}" -f $Version)
Write-Host ("files: {0}  size_mb: {1}" -f ($sumLines.Count + 1), [Math]::Round($totalBytes / 1MB, 2))
Write-Host ("sha256sums: {0}" -f $sumsPath)
Write-Host "note: package is unsigned and not uploaded; verify with SHA256SUMS before distribution"
