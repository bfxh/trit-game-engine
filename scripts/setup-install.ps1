param(
    [string]$Dest = $(if ($env:TRIT_INSTALL_DEST) { $env:TRIT_INSTALL_DEST } else { Join-Path $env:LOCALAPPDATA "Programs\TRIT Editor" })
)
$ErrorActionPreference = "Stop"
$src = $PSScriptRoot
if (-not (Test-Path -LiteralPath (Join-Path $src "editor.exe"))) { throw "安装包缺少 editor.exe" }
New-Item -ItemType Directory -Force -Path $Dest | Out-Null
$exePath = Join-Path $Dest "引擎编辑器.exe"
Copy-Item -LiteralPath (Join-Path $src "editor.exe") -Destination $exePath -Force
if (Test-Path -LiteralPath (Join-Path $src "ffmpeg.exe")) {
    $tools = Join-Path $Dest "tools"
    New-Item -ItemType Directory -Force -Path $tools | Out-Null
    Copy-Item -LiteralPath (Join-Path $src "ffmpeg.exe") -Destination (Join-Path $tools "ffmpeg.exe") -Force
}
foreach ($n in @("README.md", "CHANGELOG.md", "VERSION")) {
    if (Test-Path -LiteralPath (Join-Path $src $n)) { Copy-Item -LiteralPath (Join-Path $src $n) -Destination (Join-Path $Dest $n) -Force }
}
if (Test-Path -LiteralPath (Join-Path $src "uninstall.ps1")) {
    Copy-Item -LiteralPath (Join-Path $src "uninstall.ps1") -Destination (Join-Path $Dest "卸载引擎编辑器.ps1") -Force
    $ucmd = "@echo off`r`nchcp 65001 >nul`r`nwhere pwsh >nul 2>nul`r`nif %errorlevel%==0 (`r`n  pwsh -NoProfile -ExecutionPolicy Bypass -File `"%~dp0卸载引擎编辑器.ps1`" %*`r`n) else (`r`n  powershell -NoProfile -ExecutionPolicy Bypass -File `"%~dp0卸载引擎编辑器.ps1`" %*`r`n)`r`necho.`r`npause`r`n"
    [IO.File]::WriteAllText((Join-Path $Dest "卸载引擎编辑器.cmd"), $ucmd, (New-Object Text.UTF8Encoding($false)))
}
if ($env:TRIT_SKIP_SHORTCUT -ne "1") {
    $ws = New-Object -ComObject WScript.Shell
    $desk = [Environment]::GetFolderPath("Desktop")
    $sc = $ws.CreateShortcut((Join-Path $desk "引擎编辑器.lnk"))
    $sc.TargetPath = $exePath
    $sc.WorkingDirectory = $Dest
    $sc.IconLocation = "$exePath,0"
    $sc.Description = "TRIT 引擎编辑器"
    $sc.Save()
    $startDir = Join-Path ([Environment]::GetFolderPath("StartMenu")) "Programs\TRIT 引擎编辑器"
    New-Item -ItemType Directory -Force -Path $startDir | Out-Null
    $sc2 = $ws.CreateShortcut((Join-Path $startDir "TRIT 引擎编辑器.lnk"))
    $sc2.TargetPath = $exePath
    $sc2.WorkingDirectory = $Dest
    $sc2.IconLocation = "$exePath,0"
    $sc2.Save()
}
$ver = if (Test-Path -LiteralPath (Join-Path $Dest "VERSION")) { (Get-Content -LiteralPath (Join-Path $Dest "VERSION") -Raw).Trim() } else { "" }
Write-Host "安装完成：TRIT 引擎编辑器 v$ver -> $Dest" -ForegroundColor Green
if ($env:TRIT_SKIP_SHORTCUT -eq "1") { Write-Host "已跳过快捷方式。" } else { Write-Host "开始菜单 / 桌面快捷方式已创建；双击「引擎编辑器」即可启动。" }