$ErrorActionPreference = "Stop"

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class TritWin32 {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X; public int Y; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr hWnd, ref POINT point);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
}
"@

function Save-Window([IntPtr]$handle, [string]$path) {
    $rect = New-Object TritWin32+RECT
    if (-not [TritWin32]::GetClientRect($handle, [ref]$rect)) { throw "GetClientRect failed" }
    $origin = New-Object TritWin32+POINT
    [void][TritWin32]::ClientToScreen($handle, [ref]$origin)
    $width = $rect.Right - $rect.Left
    $height = $rect.Bottom - $rect.Top
    if ($width -le 0 -or $height -le 0) { throw "empty client rect" }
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
$log = Join-Path $env:TEMP ("trit-window-{0}.log" -f $PID)
$err = Join-Path $env:TEMP ("trit-window-{0}.err.log" -f $PID)
$env:TRIT_WINDOW_FRAMES = "900"
$env:TRIT_WINDOW_IGNORE_FOCUS = "1"
$process = Start-Process -FilePath $exe -WorkingDirectory $PSScriptRoot -PassThru `
    -RedirectStandardOutput $log -RedirectStandardError $err
try {
    $handle = [IntPtr]::Zero
    for ($i = 0; $i -lt 100; $i++) {
        Start-Sleep -Milliseconds 100
        $process.Refresh()
        if ($process.HasExited) { throw "window process exited before showing" }
        if ($process.MainWindowHandle -ne 0) {
            $handle = $process.MainWindowHandle
            break
        }
    }
    if ($handle -eq [IntPtr]::Zero) { throw "window handle not found" }

    # Keep the app above this terminal so CopyFromScreen captures it, then focus it.
    $HWND_TOPMOST = [IntPtr](-1)
    $SWP_NOSIZE = 0x0001
    $SWP_SHOWWINDOW = 0x0040
    [void][TritWin32]::SetWindowPos($handle, $HWND_TOPMOST, 32, 32, 0, 0, $SWP_NOSIZE -bor $SWP_SHOWWINDOW)
    [void][TritWin32]::SetForegroundWindow($handle)
    $rect = New-Object TritWin32+RECT
    [void][TritWin32]::GetWindowRect($handle, [ref]$rect)
    [void][TritWin32]::SetCursorPos([int](($rect.Left + $rect.Right) / 2), [int](($rect.Top + $rect.Bottom) / 2))
    [TritWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero) # left down
    [TritWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero) # left up

    # The 1024x768 resize happens around frame 60 (~1s); wait well past it.
    Start-Sleep -Milliseconds 4000
    Save-Window $handle (Join-Path $PSScriptRoot "window-1024x768.png")

    $rect = New-Object TritWin32+RECT
    [void][TritWin32]::GetWindowRect($handle, [ref]$rect)
    $cx = [int](($rect.Left + $rect.Right) / 2)
    $cy = [int](($rect.Top + $rect.Bottom) / 2)
    [void][TritWin32]::SetCursorPos($cx - 60, $cy - 30)
    Start-Sleep -Milliseconds 120
    [void][TritWin32]::SetCursorPos($cx + 120, $cy + 60)
    Start-Sleep -Milliseconds 250
    Save-Window $handle (Join-Path $PSScriptRoot "window-camera-moved.png")

    # Pause/resume is validated separately; this capture run must exit on its own.
    if (-not $process.WaitForExit(25000)) {
        throw "window did not exit within 25s"
    }
    Get-Content $log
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