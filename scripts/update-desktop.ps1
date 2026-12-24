param(
    [switch]$SkipBuild
)

# 一键更新桌面「引擎编辑器.exe」：默认先构建 release，再原子覆盖桌面快捷 exe。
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
if (-not $cargo) { throw "找不到 cargo：请先安装 Rust，或在本机配置 D:\cargo-home。" }
if (-not $env:CARGO_TARGET_DIR) {
    $env:CARGO_TARGET_DIR = if (Test-Path -LiteralPath "E:\cargo-target") { "E:\cargo-target\trit-editor-ui" } else { Join-Path $ui "target" }
}
$targetDir = $env:CARGO_TARGET_DIR
$exe = Join-Path $targetDir "release\editor-app.exe"

if (-not $SkipBuild) {
    Write-Host "[1/2] 构建 editor-app release（v$version）..." -ForegroundColor Cyan
    Push-Location $ui
    try {
        & $cargo.Source build -p editor-app --release --offline --target-dir $targetDir
        if ($LASTEXITCODE -ne 0) { throw "cargo build 失败（退出码 $LASTEXITCODE）" }
    } finally {
        Pop-Location
    }
} else {
    Write-Host "[1/2] 跳过构建（-SkipBuild）" -ForegroundColor Yellow
}

if (-not (Test-Path -LiteralPath $exe)) {
    throw "找不到 release exe：$exe（去掉 -SkipBuild 重新构建）"
}

$desktop = Join-Path $env:USERPROFILE "Desktop"
if (-not (Test-Path -LiteralPath $desktop)) { throw "桌面目录不存在：$desktop" }
$dst = Join-Path $desktop "引擎编辑器.exe"
$tmp = Join-Path $desktop "引擎编辑器.exe.tmp"

Write-Host "[2/2] 更新桌面：$dst" -ForegroundColor Cyan
try {
    Copy-Item -LiteralPath $exe -Destination $tmp -Force
    # 可选体积优化：剥离 PE 符号表（本机有 GNU strip 时约省 7 MB，不影响运行）
    $strip = Get-Command strip -ErrorAction SilentlyContinue
    if ($strip) {
        $beforeBytes = (Get-Item -LiteralPath $tmp).Length
        & $strip.Source --strip-all $tmp 2>$null
        if ($LASTEXITCODE -eq 0) {
            $savedMb = ($beforeBytes - (Get-Item -LiteralPath $tmp).Length) / 1MB
            Write-Host ("  已剥离符号表：节省 {0:N1} MB" -f $savedMb) -ForegroundColor DarkGray
        } else {
            Copy-Item -LiteralPath $exe -Destination $tmp -Force
        }
    }
    try {
        Move-Item -LiteralPath $tmp -Destination $dst -Force
    } catch {
        # PowerShell 5.1 的 Move-Item 不覆盖已有文件：退回临时文件覆盖拷贝
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        Copy-Item -LiteralPath $exe -Destination $dst -Force
    }
} catch {
    Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
    throw "写入桌面失败（如果编辑器正在运行，请先关闭再重试）：$($_.Exception.Message)"
}

$fi = Get-Item -LiteralPath $dst
$hash = (Get-FileHash -LiteralPath $dst -Algorithm SHA256).Hash
Write-Host ("完成：v{0} · {1:N1} MB · {2:yyyy-MM-dd HH:mm}" -f $version, ($fi.Length / 1MB), $fi.LastWriteTime) -ForegroundColor Green
Write-Host "SHA-256：$hash"