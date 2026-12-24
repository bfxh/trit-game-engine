param(
    [string]$OutDir = "shots",
    [string]$Exe = "E:\cargo-target\trit-editor-ui\debug\editor-app.exe",
    [string]$Size = "1440x900"
)

# PIE 暂停 / 继续 实测：起编辑器（EDITOR_VIEW=run，自动拉起 trit-window 游戏进程）→
# 点顶栏「⏸ 暂停」→ 查 trit-window 线程 WaitReason 是否变 Suspended → 截图 →
# 点「▶ 继续」→ 线程恢复 → 截图 → 清理两个进程。

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class PieWin32 {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X; public int Y; }
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr hWnd, ref POINT point);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
}
"@

$sizeParts = $Size.Split("x")
$lw = [double]$sizeParts[0]; $lh = [double]$sizeParts[1]
$outDirAbs = [System.IO.Path]::GetFullPath($OutDir)
if (-not (Test-Path $outDirAbs)) { New-Item -ItemType Directory -Path $outDirAbs | Out-Null }

function Get-ClientMetrics([IntPtr]$handle) {
    $rect = New-Object PieWin32+RECT
    if (-not [PieWin32]::GetClientRect($handle, [ref]$rect)) { throw "GetClientRect failed" }
    $origin = New-Object PieWin32+POINT
    [void][PieWin32]::ClientToScreen($handle, [ref]$origin)
    return @{ W = ($rect.Right - $rect.Left); H = ($rect.Bottom - $rect.Top); X = $origin.X; Y = $origin.Y }
}
function Focus-Editor([IntPtr]$handle) {
    # 游戏进程起来后可能把前台抢走：先抢回来（不行就点一下 Alt 绕过前台锁），否则第一次点击会被 Windows 吃掉
    [void][PieWin32]::SetForegroundWindow($handle)
    Start-Sleep -Milliseconds 150
    if ([PieWin32]::GetForegroundWindow() -ne $handle) {
        [PieWin32]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero)
        [PieWin32]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
        [void][PieWin32]::SetForegroundWindow($handle)
        Start-Sleep -Milliseconds 200
    }
    return ([PieWin32]::GetForegroundWindow() -eq $handle)
}
function Click-At([IntPtr]$handle, [double]$lx, [double]$ly) {
    $fg = Focus-Editor $handle
    Write-Output ("click {0},{1} foreground_ok={2}" -f $lx, $ly, $fg)
    $m = Get-ClientMetrics $handle
    $px = [int]($m.X + $lx * ($m.W / $lw)); $py = [int]($m.Y + $ly * ($m.H / $lh))
    [void][PieWin32]::SetCursorPos($px, $py); Start-Sleep -Milliseconds 140
    [PieWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 70
    [PieWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 420
}
function Save-Shot([IntPtr]$handle, [string]$path) {
    $m = Get-ClientMetrics $handle
    Write-Output ("Save-Shot metrics W={0} H={1} X={2} Y={3} handle={4} zero={5}" -f $m.W, $m.H, $m.X, $m.Y, $handle, ($handle -eq [IntPtr]::Zero))
    if ([int]$m.W -le 0 -or [int]$m.H -le 0) {
        throw ("bad client metrics: W={0} H={1} X={2} Y={3} handle={4}" -f $m.W, $m.H, $m.X, $m.Y, $handle)
    }
    $bmp = New-Object System.Drawing.Bitmap([int]$m.W, [int]$m.H)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try { $g.CopyFromScreen($m.X, $m.Y, 0, 0, $bmp.Size); $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    finally { $g.Dispose(); $bmp.Dispose() }
}
function Thread-States {
    $p = Get-Process -Name trit-window -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $p) { return @{ Pid = 0; Suspended = 0; Total = 0 } }
    $th = @($p.Threads)
    $sus = @($th | Where-Object { $_.WaitReason -eq "Suspended" }).Count
    return @{ Pid = $p.Id; Suspended = $sus; Total = $th.Count }
}

$env:EDITOR_WIN = $Size
$env:EDITOR_SESSION = Join-Path $env:TEMP ("pie-session-" + $PID)
$env:EDITOR_VIEW = "run"
$process = Start-Process -FilePath $Exe -PassThru
$gamePid = 0
try {
    $handle = [IntPtr]::Zero
    for ($i = 0; $i -lt 120; $i++) {
        Start-Sleep -Milliseconds 100
        $process.Refresh()
        if ($process.HasExited) { throw "editor exited early" }
        if ($process.MainWindowHandle -ne 0) {
            $cr = New-Object PieWin32+RECT
            if ([PieWin32]::GetClientRect($process.MainWindowHandle, [ref]$cr)) {
                if (($cr.Right - $cr.Left) -gt 100) { $handle = $process.MainWindowHandle; break }
            }
        }
    }
    if ($handle -eq [IntPtr]::Zero) { throw "window not found" }
    [void][PieWin32]::SetWindowPos($handle, [IntPtr](-1), 20, 20, 0, 0, 0x0041)
    [void][PieWin32]::SetForegroundWindow($handle)
    Start-Sleep -Milliseconds 6500

    $before = Thread-States
    Write-Output ("before  pid={0} suspended={1}/{2}" -f $before.Pid, $before.Suspended, $before.Total)
    if ($before.Pid -eq 0) { throw "trit-window did not start" }
    $gamePid = $before.Pid

    # 点「⏸ 暂停」（顶栏：… PID | ⏸ 暂停 | ■ 停止 | ⌘K）
    Click-At $handle 1320 22
    Start-Sleep -Milliseconds 500
    $paused = Thread-States
    Write-Output ("paused  pid={0} suspended={1}/{2}" -f $paused.Pid, $paused.Suspended, $paused.Total)
    Save-Shot $handle (Join-Path $outDirAbs "r08-pie-paused.png")

    # 点「▶ 继续」（同一位置，按钮文案已换成继续）
    Click-At $handle 1320 22
    Start-Sleep -Milliseconds 500
    $resumed = Thread-States
    Write-Output ("resumed pid={0} suspended={1}/{2}" -f $resumed.Pid, $resumed.Suspended, $resumed.Total)
    Save-Shot $handle (Join-Path $outDirAbs "r09-pie-resumed.png")
} finally {
    if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
    Get-Process -Name trit-window -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $env:EDITOR_SESSION
}