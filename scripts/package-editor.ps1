param(
    [switch]$SkipBuild,
    [switch]$NoFfmpeg,
    [switch]$NoSetup
)

# 打包 TRIT 引擎编辑器：release exe + 使用说明 + 版本/更新日志 + FFmpeg + 本地安装/卸载脚本 + ZIP。
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$ui = Join-Path $root "editor-ui"
$version = (Select-String -Path (Join-Path $ui "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value

# 从资源管理器双击启动时不会继承终端环境变量：为这台机器的离线构建缓存补默认值（存在才用）。
if (-not $env:CARGO_HOME -and (Test-Path -LiteralPath "D:\cargo-home")) { $env:CARGO_HOME = "D:\cargo-home" }
if (-not $env:RUSTUP_HOME -and (Test-Path -LiteralPath "D:\rustup-home")) { $env:RUSTUP_HOME = "D:\rustup-home" }
if (-not $env:RUSTUP_TOOLCHAIN -and (Test-Path -LiteralPath "D:\rustup-home\toolchains\1.99.0-x86_64-pc-windows-gnu")) { $env:RUSTUP_TOOLCHAIN = "1.99.0" }
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargo -and $env:CARGO_HOME) {
    $cand = Join-Path $env:CARGO_HOME "bin\cargo.exe"
    if (Test-Path -LiteralPath $cand) { $cargo = Get-Item -LiteralPath $cand; $env:Path = "$(Split-Path $cand);$env:Path" }
}
if (-not $cargo) {
    $cand = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
    if (Test-Path -LiteralPath $cand) { $cargo = Get-Item -LiteralPath $cand; $env:Path = "$(Split-Path $cand);$env:Path" }
}
if (-not $env:CARGO_TARGET_DIR) {
    $env:CARGO_TARGET_DIR = if (Test-Path -LiteralPath "E:\cargo-target") { "E:\cargo-target\trit-editor-ui" } else { Join-Path $ui "target" }
}
$targetDir = $env:CARGO_TARGET_DIR
$exe = Join-Path $targetDir "release\editor-app.exe"

if (-not $SkipBuild) {
    if (-not $cargo) { throw "找不到 cargo：请先安装 Rust，或在本机配置 D:\cargo-home。" }
    Write-Host "[1/6] 构建 editor-app release（v$version）..." -ForegroundColor Cyan
    Push-Location $ui
    try {
        & $cargo.Source build -p editor-app --release --offline --target-dir $targetDir
        if ($LASTEXITCODE -ne 0) { throw "cargo build 失败（退出码 $LASTEXITCODE）" }
    } finally {
        Pop-Location
    }
} else {
    Write-Host "[1/6] 跳过构建（-SkipBuild）" -ForegroundColor Yellow
}
if (-not (Test-Path -LiteralPath $exe)) { throw "找不到 release exe：$exe" }

Write-Host "[2/6] 组装发布目录..." -ForegroundColor Cyan
$dist = Join-Path $root "dist"
$name = "TRIT-Editor-$version-windows-x64"
$pkg = Join-Path $dist $name
if (Test-Path -LiteralPath $pkg) { Remove-Item -LiteralPath $pkg -Recurse -Force }
New-Item -ItemType Directory -Force -Path $pkg | Out-Null
Copy-Item -LiteralPath $exe -Destination (Join-Path $pkg "引擎编辑器.exe")
# 可选体积优化：剥离 PE 符号表（本机有 GNU strip 时约省 7 MB，不影响运行）
$strip = Get-Command strip -ErrorAction SilentlyContinue
if ($strip) {
    $pkgExe = Join-Path $pkg "引擎编辑器.exe"
    $beforeBytes = (Get-Item -LiteralPath $pkgExe).Length
    & $strip.Source --strip-all $pkgExe 2>$null
    if ($LASTEXITCODE -eq 0) {
        $savedMb = ($beforeBytes - (Get-Item -LiteralPath $pkgExe).Length) / 1MB
        Write-Host ("  已剥离符号表：节省 {0:N1} MB" -f $savedMb) -ForegroundColor DarkGray
    } else {
        Copy-Item -LiteralPath $exe -Destination $pkgExe -Force
    }
}
Copy-Item -LiteralPath (Join-Path $root "README.md") -Destination (Join-Path $pkg "README.md")
Copy-Item -LiteralPath (Join-Path $root "CHANGELOG.md") -Destination (Join-Path $pkg "CHANGELOG.md")
Copy-Item -LiteralPath (Join-Path $root "VERSION") -Destination (Join-Path $pkg "VERSION")

$ffBundled = $false
if (-not $NoFfmpeg) {
    $ff = $null
    $cmd = Get-Command ffmpeg -ErrorAction SilentlyContinue
    if ($cmd) { $ff = $cmd.Source }
    if (-not $ff) { $ff = $env:TRIT_FFMPEG }
    if (-not $ff) {
        $known = Get-ChildItem -Path "F:\tools\ffmpeg-*\bin\ffmpeg.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($known) { $ff = $known.FullName }
    }
    if ($ff -and (Test-Path -LiteralPath $ff)) {
        $tools = Join-Path $pkg "tools"
        New-Item -ItemType Directory -Force -Path $tools | Out-Null
        Copy-Item -LiteralPath $ff -Destination (Join-Path $tools "ffmpeg.exe")
        $ffBundled = $true
        Write-Host "  已内置 ffmpeg：$ff" -ForegroundColor DarkGray
    } else {
        Write-Warning "未找到 ffmpeg：安装包内不内置 ffmpeg，MP4/WebM 导出需目标机器 PATH 中有 ffmpeg。"
    }
}

Write-Host "[3/6] 生成安装 / 卸载脚本..." -ForegroundColor Cyan
@'
param(
    [string]$Dest = (Join-Path $env:LOCALAPPDATA "Programs\TRIT Editor"),
    [switch]$NoShortcut
)
$ErrorActionPreference = "Stop"
$src = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not (Test-Path -LiteralPath (Join-Path $src "引擎编辑器.exe"))) { throw "安装包缺少 引擎编辑器.exe" }
New-Item -ItemType Directory -Force -Path $Dest | Out-Null
Write-Host "正在安装到：$Dest"
Get-ChildItem -LiteralPath $src -Force | Where-Object { $_.Name -notin @("安装引擎编辑器.ps1", "安装引擎编辑器.cmd", "卸载引擎编辑器.ps1", "卸载引擎编辑器.cmd") } | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $Dest $_.Name) -Recurse -Force
}
# 卸载脚本也放进安装目录
Copy-Item -LiteralPath (Join-Path $src "卸载引擎编辑器.ps1") -Destination (Join-Path $Dest "卸载引擎编辑器.ps1") -Force
Copy-Item -LiteralPath (Join-Path $src "卸载引擎编辑器.cmd") -Destination (Join-Path $Dest "卸载引擎编辑器.cmd") -Force
if (-not $NoShortcut) {
    $ws = New-Object -ComObject WScript.Shell
    $exePath = Join-Path $Dest "引擎编辑器.exe"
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
Write-Host "安装完成：TRIT 引擎编辑器 v$ver" -ForegroundColor Green
if ($NoShortcut) { Write-Host "已跳过快捷方式（-NoShortcut）。" } else { Write-Host "开始菜单 / 桌面快捷方式已创建；双击「引擎编辑器」即可启动。" }
'@ | Set-Content -LiteralPath (Join-Path $pkg "安装引擎编辑器.ps1") -Encoding UTF8

@'
@echo off
chcp 65001 >nul
where pwsh >nul 2>nul
if %errorlevel%==0 (
  pwsh -NoProfile -ExecutionPolicy Bypass -File "%~dp0安装引擎编辑器.ps1" %*
) else (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0安装引擎编辑器.ps1" %*
)
echo.
pause
'@ | Set-Content -LiteralPath (Join-Path $pkg "安装引擎编辑器.cmd") -Encoding UTF8

@'
param(
    [string]$Dest = (Join-Path $env:LOCALAPPDATA "Programs\TRIT Editor")
)
$ErrorActionPreference = "Stop"
if (Test-Path -LiteralPath $Dest) {
    Remove-Item -LiteralPath $Dest -Recurse -Force
    Write-Host "已卸载并删除：$Dest" -ForegroundColor Green
} else {
    Write-Host "未找到安装目录：$Dest（可能已经卸载）"
}
$deskLnk = Join-Path ([Environment]::GetFolderPath("Desktop")) "引擎编辑器.lnk"
if (Test-Path -LiteralPath $deskLnk) { Remove-Item -LiteralPath $deskLnk -Force }
$startDir = Join-Path ([Environment]::GetFolderPath("StartMenu")) "Programs\TRIT 引擎编辑器"
if (Test-Path -LiteralPath $startDir) { Remove-Item -LiteralPath $startDir -Recurse -Force }
Write-Host "快捷方式已清理（桌面上的 引擎编辑器.exe 不会自动删除）。"
'@ | Set-Content -LiteralPath (Join-Path $pkg "卸载引擎编辑器.ps1") -Encoding UTF8

@'
@echo off
chcp 65001 >nul
where pwsh >nul 2>nul
if %errorlevel%==0 (
  pwsh -NoProfile -ExecutionPolicy Bypass -File "%~dp0卸载引擎编辑器.ps1" %*
) else (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0卸载引擎编辑器.ps1" %*
)
echo.
pause
'@ | Set-Content -LiteralPath (Join-Path $pkg "卸载引擎编辑器.cmd") -Encoding UTF8

# Windows PowerShell 5.1 读 UTF-8 无 BOM 的中文会乱码：统一补 BOM
foreach ($f in @("安装引擎编辑器.ps1", "卸载引擎编辑器.ps1")) {
    $p = Join-Path $pkg $f
    $text = [IO.File]::ReadAllText($p, [Text.Encoding]::UTF8)
    [IO.File]::WriteAllText($p, $text, (New-Object Text.UTF8Encoding($true)))
}

Write-Host "[4/6] 压缩 ZIP..." -ForegroundColor Cyan
$zip = Join-Path $dist "$name.zip"
if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
Compress-Archive -Path (Join-Path $pkg "*") -DestinationPath $zip -CompressionLevel Optimal
$zipMb = (Get-Item -LiteralPath $zip).Length / 1MB

$setupExe = Join-Path $dist "TRIT-Editor-$version-Setup.exe"
$setupMb = 0
if (-not $NoSetup) {
    Write-Host "[5/6] 生成单文件安装包 Setup.exe（IExpress）..." -ForegroundColor Cyan
    $ie = Join-Path $env:WINDIR "System32\iexpress.exe"
    if (-not (Test-Path -LiteralPath $ie)) {
        Write-Warning "未找到 iexpress.exe，跳过 Setup.exe；可解压 ZIP 后运行「安装引擎编辑器.cmd」。"
    } else {
        $setupWork = Join-Path ([IO.Path]::GetTempPath()) ("trit-setup-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
        $sf = Join-Path $setupWork "files"
        New-Item -ItemType Directory -Force -Path $sf | Out-Null
        try {
            Copy-Item -LiteralPath (Join-Path $pkg "引擎编辑器.exe") -Destination (Join-Path $sf "editor.exe")
            foreach ($n in @("README.md", "CHANGELOG.md", "VERSION")) {
                Copy-Item -LiteralPath (Join-Path $pkg $n) -Destination (Join-Path $sf $n)
            }
            $sfxFiles = @("editor.exe", "install.ps1", "uninstall.ps1", "README.md", "CHANGELOG.md", "VERSION")
            if ($ffBundled) {
                Copy-Item -LiteralPath (Join-Path $pkg "tools\ffmpeg.exe") -Destination (Join-Path $sf "ffmpeg.exe")
                $sfxFiles += "ffmpeg.exe"
            }
            $setupInstallSrc = Join-Path $PSScriptRoot "setup-install.ps1"
            if (Test-Path -LiteralPath $setupInstallSrc) {
                Copy-Item -LiteralPath $setupInstallSrc -Destination (Join-Path $sf "install.ps1")
            } else {
                throw "缺少 scripts\setup-install.ps1"
            }
            Copy-Item -LiteralPath (Join-Path $pkg "卸载引擎编辑器.ps1") -Destination (Join-Path $sf "uninstall.ps1")

            $sedText = @"
[Version]
Class=IEXPRESS
SEDVersion=3
[Options]
PackagePurpose=InstallApp
ShowInstallProgramWindow=1
HideExtractAnimation=0
UseLongFileName=1
InsideCompressed=0
CAB_FixedSize=0
CAB_ResvCodeSigning=0
RebootMode=N
InstallPrompt=
DisplayLicense=
FinishMessage=
TargetName=$setupExe
FriendlyName=TRIT Editor $version Setup
AppLaunched=powershell.exe -NoProfile -ExecutionPolicy Bypass -File install.ps1
PostInstallCmd=<None>
AdminQuietInstCmd=
UserQuietInstCmd=
SourceFiles=SourceFiles
[Strings]
"@
            for ($k = 0; $k -lt $sfxFiles.Count; $k++) {
                $sedText += "`r`nFILE$k=`"$($sfxFiles[$k])`""
            }
            $sedText += @"

[SourceFiles]
SourceFiles0=$sf\
[SourceFiles0]
"@
            for ($k = 0; $k -lt $sfxFiles.Count; $k++) {
                $sedText += "`r`n%FILE$k%="
            }
            [IO.File]::WriteAllText((Join-Path $setupWork "setup.sed"), $sedText, [Text.Encoding]::ASCII)
            if (Test-Path -LiteralPath $setupExe) { Remove-Item -LiteralPath $setupExe -Force }
            $sp = Start-Process -FilePath $ie -ArgumentList '/N', '/Q', (Join-Path $setupWork "setup.sed") -Wait -PassThru -NoNewWindow
            if ($sp.ExitCode -eq 0 -and (Test-Path -LiteralPath $setupExe)) {
                $setupMb = (Get-Item -LiteralPath $setupExe).Length / 1MB
            } else {
                Write-Warning "Setup.exe 生成失败（iexpress 退出码 $($sp.ExitCode)）；ZIP 安装包仍可用。"
            }
        } finally {
            Remove-Item -LiteralPath $setupWork -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
} else {
    Write-Host "[5/6] 跳过 Setup.exe（-NoSetup）" -ForegroundColor Yellow
}

Write-Host "[6/6] 完成：" -ForegroundColor Green
Write-Host ("  目录：{0}（{1:N1} MB exe）" -f $pkg, ((Get-Item -LiteralPath (Join-Path $pkg "引擎编辑器.exe")).Length / 1MB))
Write-Host ("  ZIP ：{0}（{1:N1} MB）" -f $zip, $zipMb)
if ($setupMb -gt 0) { Write-Host ("  Setup：{0}（{1:N1} MB，双击安装到用户目录并建快捷方式）" -f $setupExe, $setupMb) }
Write-Host "  安装：双击 Setup.exe；或解压 ZIP 后双击「安装引擎编辑器.cmd」；或直接运行「引擎编辑器.exe」。"
Write-Host "  更新桌面 exe：项目根目录双击「更新桌面编辑器.cmd」，或运行 scripts\update-desktop.ps1。"