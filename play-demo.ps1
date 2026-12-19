$ErrorActionPreference = "Stop"

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class TritPlayWin32 {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X; public int Y; }
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr hWnd, ref POINT point);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
}
"@

function Get-LiveHandle {
    $live = Get-Process -Name trit-window -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
    if ($live) { return $live.MainWindowHandle }
    return [IntPtr]::Zero
}

function Send-Key([IntPtr]$h, [uint32]$vk, [uint32]$scan, [bool]$down) {
    # Direct window messages keep the demo script working even when the window
    # cannot take foreground focus from a background automation session.
    if ($down) {
        $lparam = [int64](1 -bor ($scan -shl 16))
        [void][TritPlayWin32]::PostMessage($h, 0x0100, [IntPtr]([int64]$vk), [IntPtr]$lparam)
    } else {
        $lparam = [int64](1 -bor ($scan -shl 16) -bor 0xC0000000)
        [void][TritPlayWin32]::PostMessage($h, 0x0101, [IntPtr]([int64]$vk), [IntPtr]$lparam)
    }
}

function Save-Client([IntPtr]$handle, [string]$path) {
    $width = 0
    $height = 0
    for ($try = 0; $try -lt 30; $try++) {
        $live = Get-LiveHandle
        if ($live -ne [IntPtr]::Zero) { $handle = $live }
        $rect = New-Object TritPlayWin32+RECT
        if ([TritPlayWin32]::GetClientRect($handle, [ref]$rect)) {
            $width = $rect.Right - $rect.Left
            $height = $rect.Bottom - $rect.Top
            if ($width -gt 0 -and $height -gt 0) { break }
        }
        Start-Sleep -Milliseconds 100
    }
    $origin = New-Object TritPlayWin32+POINT
    [void][TritPlayWin32]::ClientToScreen($handle, [ref]$origin)
    if ($width -le 0 -or $height -le 0) { throw "invalid client size $width x $height" }
    $bitmap = New-Object System.Drawing.Bitmap($width, $height)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen($origin.X, $origin.Y, 0, 0, $bitmap.Size)
        $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $graphics.Dispose()
        $bitmap.Dispose()
    }
    Write-Output ("screenshot {0} {1}x{2}" -f $path, $width, $height)
}

$exe = "E:\cargo-target\trit-window\debug\trit-window.exe"
$log = Join-Path $env:TEMP ("trit-play-{0}.log" -f $PID)
$err = Join-Path $env:TEMP ("trit-play-{0}.err.log" -f $PID)
$env:TRIT_WINDOW_FRAMES = "900"
$env:TRIT_WINDOW_IGNORE_FOCUS = "1"
$process = Start-Process -FilePath $exe -WorkingDirectory $PSScriptRoot -PassThru
try {
    $handle = [IntPtr]::Zero
    for ($i = 0; $i -lt 100; $i++) {
        Start-Sleep -Milliseconds 100
        $process.Refresh()
        if ($process.HasExited) { throw "window process exited before showing" }
        $live = Get-Process -Name trit-window -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
        if ($live) {
            $handle = $live.MainWindowHandle
            break
        }
    }
    if ($handle -eq [IntPtr]::Zero) { throw "window handle not found" }

    # The first visible handle can still be the transient winit window; let the
    # app finish initialising, then target the settled host window.
    Start-Sleep -Milliseconds 2000
    $handle = Get-LiveHandle
    [void][TritPlayWin32]::SetWindowPos($handle, [IntPtr](-1), 32, 32, 0, 0, 0x0001 -bor 0x0040)
    [void][TritPlayWin32]::SetForegroundWindow($handle)
    Start-Sleep -Milliseconds 500
    $handle = Get-LiveHandle
    $rect = New-Object TritPlayWin32+RECT
    [void][TritPlayWin32]::GetClientRect($handle, [ref]$rect)
    $origin = New-Object TritPlayWin32+POINT
    [void][TritPlayWin32]::ClientToScreen($handle, [ref]$origin)
    [void][TritPlayWin32]::SetCursorPos($origin.X + 500, $origin.Y + 400)
    [TritPlayWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
    [TritPlayWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)

    Start-Sleep -Milliseconds 3000
    Save-Client $handle (Join-Path $PSScriptRoot "window-game-start.png")

    # Hold W: the first crystal is straight ahead at +Z.
    Send-Key $handle 0x57 0x11 $true
    Start-Sleep -Milliseconds 4700
    Send-Key $handle 0x57 0x11 $false
    Start-Sleep -Milliseconds 500
    Save-Client $handle (Join-Path $PSScriptRoot "window-game-collected.png")

    Send-Key $handle 0x20 0x39 $true
    Send-Key $handle 0x20 0x39 $false
    Start-Sleep -Milliseconds 500
    Save-Client $handle (Join-Path $PSScriptRoot "window-game-paused.png")
    Send-Key $handle 0x20 0x39 $true
    Send-Key $handle 0x20 0x39 $false

    if (-not $process.WaitForExit(20000)) {
        throw "window did not exit within 20s"
    }
    if (Test-Path $log) { Get-Content $log }
    if (Test-Path $err) {
        $stderr = Get-Content $err
        if ($stderr) { Write-Output "STDERR:"; $stderr }
    }
} catch {
    Write-Output ("SCRIPT ERROR: {0}" -f $_)
    if (Test-Path $log) { Write-Output "APP LOG:"; Get-Content $log }
    if (Test-Path $err) { Write-Output "APP STDERR:"; Get-Content $err }
    throw
} finally {
    if (-not $process.HasExited) {
        $process.Kill()
        $process.WaitForExit()
    }
    Remove-Item -Force -ErrorAction SilentlyContinue $log, $err
}