param(
    [string]$View = "",
    [string]$Out = "shot.png",
    [int]$WaitMs = 2200,
    [string]$Size = "1280x820",
    [string]$Clicks = "",
    [string]$Drag = "",
    # MDrag "x1,y1,x2,y2"：鼠标中键按住拖动（测中键平移视角）
    [string]$MDrag = "",
    # RDrag "x1,y1,x2,y2"：鼠标右键按住拖动（测右键旋转视角，不应弹右键菜单）
    [string]$RDrag = "",
    # SpaceDrag "x1,y1,x2,y2"：按住空格 + 鼠标左键拖动（测空格平移视角，不应抓取特效）
    [string]$SpaceDrag = "",
    # MDblClick "x,y"：鼠标中键双击（测中键双击复位视角）
    [string]$MDblClick = "",
    [string]$ClicksAfterDrag = "",
    [string]$Wheel = "",
    [string]$ClicksAfterWheel = "",
    [string]$Wheel2 = "",
    [string]$TypeText = "",
    [string]$Keys = "",
    # ClicksAfterKeys "x,y;x2,y2"：先按键（如粘贴搜索词）再左键点若干位置
    [string]$ClicksAfterKeys = "",
    [string]$KeysAfterDrag = "",
    [int]$WaitAfterMs = 500,
    # MidCopy "src>dst"：窗口起来后、操作前悄悄复制一个文件（测「外面新建 .prefab → 资源页自动刷新」）
    [string]$MidCopy = "",
    # HoldDrag "x1,y1,x2,y2"：按住拖到目标但不松手，保持悬停态截图（测拖拽落点提示），截图后再松开
    [string]$HoldDrag = "",
    # ParkMouse "x,y"：截图前把鼠标挪到空白处（避免悬停提示 / 预览挡在截图里）
    [string]$ParkMouse = "",
    # DblClick "x,y"：在指定位置双击（两次按下抬起间隔约 110 ms，落在 egui 的双击阈值内）
    [string]$DblClick = "",
    # CtrlClick "x,y;x2,y2"：Ctrl+左键逐个点（时间线 / 视口多选）
    [string]$CtrlClick = "",
    [string]$Exe = "E:\cargo-target\trit-editor-ui\debug\editor-app.exe"
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class ShotWin32 {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X; public int Y; }
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr hWnd, ref POINT point);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code, uint mapType);
}
"@

# 键鼠修饰键 / 快捷键（不用 SendKeys）：click 规格前缀 "ctrl:380,147" / "shift:380,147"，或 -Keys "ctrl+c;del"
$VK = @{ ctrl=0x11; shift=0x10; alt=0x12; enter=0x0d; esc=0x1b; del=0x2e; back=0x08; space=0x20
         a=0x41; c=0x43; d=0x44; e=0x45; f=0x46; o=0x4f; s=0x53; v=0x56; y=0x59; z=0x5a; b=0x42; k=0x4b
         r=0x52; w=0x57; x=0x58; f2=0x71; up=0x26; down=0x28; left=0x25; right=0x27; eq=0xbb; minus=0xbd; zero=0x30
         j=0x4a; i=0x49; l=0x4c; comma=0xbc; period=0xbe
         lbr=0xdb; rbr=0xdd }
# 带真实扫描码发送（扫描码为 0 的合成按键会把 Shift 修饰态冲掉）；方向键另加扩展键标志 0x1
function Send-KeyEvent([string]$k, [uint32]$up) {
    $name = $k.Trim().ToLower()
    $vk = [byte]$VK[$name]
    $scan = [byte][ShotWin32]::MapVirtualKey([uint32]$vk, 0)
    $ext = 0
    if (@("up","down","left","right","del") -contains $name) { $ext = 1 }
    [ShotWin32]::keybd_event($vk, $scan, ($ext -bor $up), [UIntPtr]::Zero)
}
function Key-Down([string]$k) { Send-KeyEvent $k 0 }
function Key-Up([string]$k) { Send-KeyEvent $k 2 }
function Send-Combo([string]$combo) {
    $parts = @($combo.Split("+") | ForEach-Object { $_.Trim().ToLower() } | Where-Object { $_ -ne "" })
    if ($parts.Count -eq 0) { return }
    foreach ($k in $parts) { Key-Down $k; Start-Sleep -Milliseconds 55 }
    # 带修饰键的组合按住久一点再松（≈350 ms）：实测合成按键的修饰键状态在这一帧里要被程序读到，
    # 松开太快会出现「主键到了、修饰键已经抬了」的时序问题
    if ($parts.Count -gt 1) { Start-Sleep -Milliseconds 350 } else { Start-Sleep -Milliseconds 150 }
    for ($i = $parts.Count - 1; $i -ge 0; $i--) { Key-Up $parts[$i]; Start-Sleep -Milliseconds 45 }
    Start-Sleep -Milliseconds 20
}

function Get-ClientMetrics([IntPtr]$handle) {
    $rect = New-Object ShotWin32+RECT
    if (-not [ShotWin32]::GetClientRect($handle, [ref]$rect)) { throw "GetClientRect failed" }
    $origin = New-Object ShotWin32+POINT
    [void][ShotWin32]::ClientToScreen($handle, [ref]$origin)
    return @{
        W = ($rect.Right - $rect.Left); H = ($rect.Bottom - $rect.Top); X = $origin.X; Y = $origin.Y
    }
}

function Convert-Point([IntPtr]$handle, [string]$spec, [double]$lw, [double]$lh) {
    $m = Get-ClientMetrics $handle
    $parts = $spec.Split(",")
    $lx = [double]$parts[0]; $ly = [double]$parts[1]
    $px = [int]($m.X + $lx * ($m.W / $lw))
    $py = [int]($m.Y + $ly * ($m.H / $lh))
    return @{ X = $px; Y = $py }
}

$sizeParts = $Size.Split("x")
$lw = [double]$sizeParts[0]; $lh = [double]$sizeParts[1]
$outPath = [System.IO.Path]::GetFullPath($Out)
$outDir = [System.IO.Path]::GetDirectoryName($outPath)
if (-not (Test-Path $outDir)) { New-Item -ItemType Directory -Path $outDir | Out-Null }

$env:EDITOR_WIN = $Size
$env:EDITOR_SESSION = Join-Path $env:TEMP ("editor-session-" + $PID)
$log = Join-Path $env:TEMP ("trit-studio-" + $PID + ".log")
$err = Join-Path $env:TEMP ("trit-studio-" + $PID + ".err.log")
if ($View -ne "") { $env:EDITOR_VIEW = $View }
$process = Start-Process -FilePath $Exe -ArgumentList @() -PassThru `
    -RedirectStandardOutput $log -RedirectStandardError $err
try {
    $handle = [IntPtr]::Zero
    for ($i = 0; $i -lt 120; $i++) {
        Start-Sleep -Milliseconds 100
        $process.Refresh()
        if ($process.HasExited) {
            $e = ""
            if (Test-Path $err) { $e = Get-Content $err -Raw }
            throw "process exited before showing window: $e"
        }
        if ($process.MainWindowHandle -ne 0) {
            $cand = $process.MainWindowHandle
            $cr = New-Object ShotWin32+RECT
            if ([ShotWin32]::GetClientRect($cand, [ref]$cr)) {
                $cw = $cr.Right - $cr.Left; $chh = $cr.Bottom - $cr.Top
                if ($cw -gt 100 -and $chh -gt 100) { $handle = $cand; break }
            }
        }
    }
    if ($handle -eq [IntPtr]::Zero) { throw "window handle not found" }

    $HWND_TOPMOST = [IntPtr](-1)
    $SWP_NOSIZE = 0x0001; $SWP_SHOWWINDOW = 0x0040
    [void][ShotWin32]::SetWindowPos($handle, $HWND_TOPMOST, 20, 20, 0, 0, $SWP_NOSIZE -bor $SWP_SHOWWINDOW)
    [void][ShotWin32]::SetForegroundWindow($handle)
    Start-Sleep -Milliseconds 120
    if ([ShotWin32]::GetForegroundWindow() -ne $handle) {
        # 经典绕前台锁：轻点一下 Alt 再抢一次
        [ShotWin32]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero)
        [ShotWin32]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
        [void][ShotWin32]::SetForegroundWindow($handle)
    }
    Write-Output ("foreground_ok=" + ([ShotWin32]::GetForegroundWindow() -eq $handle))
    Start-Sleep -Milliseconds $WaitMs

    if ($MidCopy -ne "") {
        $mc = $MidCopy.Split(">", 2)
        Copy-Item -LiteralPath $mc[0].Trim() -Destination $mc[1].Trim() -Force
        Start-Sleep -Milliseconds 700
    }

    if ($Clicks -ne "") {
        foreach ($c in $Clicks.Split(";")) {
            if ($c.Trim() -eq "") { continue }
            $mods = @(); $spec = $c.Trim(); $btn = "left"
            if ($spec.Contains(":")) { $mm = $spec.Split(":", 2); $spec = $mm[1]; $mods = $mm[0].Split("+") }
            if ($mods -contains "right") { $btn = "right"; $mods = @($mods | Where-Object { $_ -ne "right" }) }
            $p = Convert-Point $handle $spec $lw $lh
            foreach ($m in $mods) { Key-Down $m; Start-Sleep -Milliseconds 60 }
            [void][ShotWin32]::SetCursorPos($p.X, $p.Y)
            Start-Sleep -Milliseconds 120
            if ($btn -eq "right") {
                [ShotWin32]::mouse_event(0x0008, 0, 0, 0, [UIntPtr]::Zero)
                Start-Sleep -Milliseconds 60
                [ShotWin32]::mouse_event(0x0010, 0, 0, 0, [UIntPtr]::Zero)
            } else {
                [ShotWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
                Start-Sleep -Milliseconds 60
                [ShotWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
            }
            Start-Sleep -Milliseconds 90
            for ($mi = $mods.Count - 1; $mi -ge 0; $mi--) { Key-Up $mods[$mi] }
            Start-Sleep -Milliseconds 300
        }
    }

    if ($Keys -ne "") {
        foreach ($combo in $Keys.Split(";")) {
            if ($combo.Trim() -eq "") { continue }
            Send-Combo $combo
            Start-Sleep -Milliseconds 260
        }
    }

    if ($ClicksAfterKeys -ne "") {
        Start-Sleep -Milliseconds 500
        foreach ($c in $ClicksAfterKeys.Split(";")) {
            if ($c.Trim() -eq "") { continue }
            $p = Convert-Point $handle $c $lw $lh
            [void][ShotWin32]::SetCursorPos($p.X, $p.Y)
            Start-Sleep -Milliseconds 140
            [ShotWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 60
            [ShotWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 320
        }
    }

    if ($Wheel -ne "") {
        # 格式 "x,y,notches"（notches 为滚动格数，正数向下滚）；可加修饰键前缀 "ctrl:x,y,notches"（Ctrl+滚轮缩放）
        $wspec = $Wheel; $wmods = @()
        if ($wspec.Contains(":")) { $wm = $wspec.Split(":", 2); $wspec = $wm[1]; $wmods = $wm[0].Split("+") }
        $w = $wspec.Split(",")
        $p = Convert-Point $handle ($w[0] + "," + $w[1]) $lw $lh
        [void][ShotWin32]::SetCursorPos($p.X, $p.Y)
        foreach ($m in $wmods) { Key-Down $m; Start-Sleep -Milliseconds 60 }
        Start-Sleep -Milliseconds 150
        $notches = [int]$w[2]
        # mouse_event 的 dwData 是 UInt32，负的滚轮量要用二进制补码位模式传入
        $one = [BitConverter]::ToUInt32([BitConverter]::GetBytes([int32](-120 * [Math]::Sign($notches))), 0)
        for ($k = 0; $k -lt [Math]::Abs($notches); $k++) {
            [ShotWin32]::mouse_event(0x0800, 0, 0, $one, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 40
        }
        for ($mi = $wmods.Count - 1; $mi -ge 0; $mi--) { Key-Up $wmods[$mi] }
        Start-Sleep -Milliseconds 300
    }

    if ($ClicksAfterWheel -ne "") {
        Start-Sleep -Milliseconds 600
        foreach ($c in $ClicksAfterWheel.Split(";")) {
            if ($c.Trim() -eq "") { continue }
            $p = Convert-Point $handle $c $lw $lh
            [void][ShotWin32]::SetCursorPos($p.X, $p.Y)
            Start-Sleep -Milliseconds 120
            [ShotWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 60
            [ShotWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 320
        }
    }

    if ($Wheel2 -ne "") {
        $w = $Wheel2.Split(",")
        $p = Convert-Point $handle ($w[0] + "," + $w[1]) $lw $lh
        [void][ShotWin32]::SetCursorPos($p.X, $p.Y)
        Start-Sleep -Milliseconds 150
        $notches = [int]$w[2]
        $one = [BitConverter]::ToUInt32([BitConverter]::GetBytes([int32](-120 * [Math]::Sign($notches))), 0)
        for ($k = 0; $k -lt [Math]::Abs($notches); $k++) {
            [ShotWin32]::mouse_event(0x0800, 0, 0, $one, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 40
        }
        Start-Sleep -Milliseconds 300
    }

    if ($TypeText -ne "") {
        [System.Windows.Forms.SendKeys]::SendWait($TypeText)
        Start-Sleep -Milliseconds 200
    }

    if ($HoldDrag -ne "") {
        $hd = $HoldDrag.Split(",")
        $a = Convert-Point $handle ($hd[0] + "," + $hd[1]) $lw $lh
        $b = Convert-Point $handle ($hd[2] + "," + $hd[3]) $lw $lh
        [void][ShotWin32]::SetCursorPos($a.X, $a.Y)
        Start-Sleep -Milliseconds 180
        [ShotWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 120
        for ($k = 1; $k -le 14; $k++) {
            $x = [int]($a.X + ($b.X - $a.X) * $k / 14)
            $y = [int]($a.Y + ($b.Y - $a.Y) * $k / 14)
            [void][ShotWin32]::SetCursorPos($x, $y)
            Start-Sleep -Milliseconds 28
        }
        # 停在目标上不松手：等界面把 hover 落点提示画出来再交给后面截图
        Start-Sleep -Milliseconds 450
    }

    if ($Drag -ne "") {
        $d = $Drag.Split(",")
        $a = Convert-Point $handle ($d[0] + "," + $d[1]) $lw $lh
        $b = Convert-Point $handle ($d[2] + "," + $d[3]) $lw $lh
        [void][ShotWin32]::SetCursorPos($a.X, $a.Y)
        Start-Sleep -Milliseconds 150
        [ShotWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
        for ($k = 1; $k -le 10; $k++) {
            $x = [int]($a.X + ($b.X - $a.X) * $k / 10)
            $y = [int]($a.Y + ($b.Y - $a.Y) * $k / 10)
            [void][ShotWin32]::SetCursorPos($x, $y)
            Start-Sleep -Milliseconds 25
        }
        [ShotWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 250
    }

    if ($MDrag -ne "") {
        # 可加修饰键前缀：shift:x1,y1,x2,y2（Shift+中键环绕）/ ctrl:x1,y1,x2,y2（Ctrl+中键远近）
        $mspec = $MDrag; $mmods = @()
        if ($mspec.Contains(":")) { $mm = $mspec.Split(":", 2); $mspec = $mm[1]; $mmods = $mm[0].Split("+") }
        $d = $mspec.Split(",")
        $a = Convert-Point $handle ($d[0] + "," + $d[1]) $lw $lh
        $b = Convert-Point $handle ($d[2] + "," + $d[3]) $lw $lh
        [void][ShotWin32]::SetCursorPos($a.X, $a.Y)
        foreach ($m in $mmods) { Key-Down $m; Start-Sleep -Milliseconds 60 }
        Start-Sleep -Milliseconds 150
        [ShotWin32]::mouse_event(0x0020, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 80
        for ($k = 1; $k -le 14; $k++) {
            $x = [int]($a.X + ($b.X - $a.X) * $k / 14)
            $y = [int]($a.Y + ($b.Y - $a.Y) * $k / 14)
            [void][ShotWin32]::SetCursorPos($x, $y)
            Start-Sleep -Milliseconds 25
        }
        [ShotWin32]::mouse_event(0x0040, 0, 0, 0, [UIntPtr]::Zero)
        for ($mi = $mmods.Count - 1; $mi -ge 0; $mi--) { Key-Up $mmods[$mi] }
        Start-Sleep -Milliseconds 250
    }

    if ($RDrag -ne "") {
        $d = $RDrag.Split(",")
        $a = Convert-Point $handle ($d[0] + "," + $d[1]) $lw $lh
        $b = Convert-Point $handle ($d[2] + "," + $d[3]) $lw $lh
        [void][ShotWin32]::SetCursorPos($a.X, $a.Y)
        Start-Sleep -Milliseconds 150
        [ShotWin32]::mouse_event(0x0008, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 80
        for ($k = 1; $k -le 14; $k++) {
            $x = [int]($a.X + ($b.X - $a.X) * $k / 14)
            $y = [int]($a.Y + ($b.Y - $a.Y) * $k / 14)
            [void][ShotWin32]::SetCursorPos($x, $y)
            Start-Sleep -Milliseconds 25
        }
        [ShotWin32]::mouse_event(0x0010, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 250
    }

    if ($SpaceDrag -ne "") {
        $d = $SpaceDrag.Split(",")
        $a = Convert-Point $handle ($d[0] + "," + $d[1]) $lw $lh
        $b = Convert-Point $handle ($d[2] + "," + $d[3]) $lw $lh
        [void][ShotWin32]::SetCursorPos($a.X, $a.Y)
        Key-Down "space"
        Start-Sleep -Milliseconds 150
        [ShotWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 80
        for ($k = 1; $k -le 14; $k++) {
            $x = [int]($a.X + ($b.X - $a.X) * $k / 14)
            $y = [int]($a.Y + ($b.Y - $a.Y) * $k / 14)
            [void][ShotWin32]::SetCursorPos($x, $y)
            Start-Sleep -Milliseconds 25
        }
        [ShotWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 80
        Key-Up "space"
        Start-Sleep -Milliseconds 250
    }

    if ($MDblClick -ne "") {
        $p = Convert-Point $handle $MDblClick $lw $lh
        [void][ShotWin32]::SetCursorPos($p.X, $p.Y)
        Start-Sleep -Milliseconds 150
        for ($k = 0; $k -lt 2; $k++) {
            [ShotWin32]::mouse_event(0x0020, 0, 0, 0, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 45
            [ShotWin32]::mouse_event(0x0040, 0, 0, 0, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 65
        }
        Start-Sleep -Milliseconds 350
    }

    if ($ClicksAfterDrag -ne "") {
        foreach ($c in $ClicksAfterDrag.Split(";")) {
            if ($c.Trim() -eq "") { continue }
            $p = Convert-Point $handle $c $lw $lh
            [void][ShotWin32]::SetCursorPos($p.X, $p.Y)
            Start-Sleep -Milliseconds 120
            [ShotWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 60
            [ShotWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 320
        }
    }

    if ($DblClick -ne "") {
        foreach ($c in $DblClick.Split(";")) {
            if ($c.Trim() -eq "") { continue }
            $p = Convert-Point $handle $c $lw $lh
            [void][ShotWin32]::SetCursorPos($p.X, $p.Y)
            Start-Sleep -Milliseconds 150
            for ($k = 0; $k -lt 2; $k++) {
                [ShotWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
                Start-Sleep -Milliseconds 45
                [ShotWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
                Start-Sleep -Milliseconds 65
            }
            Start-Sleep -Milliseconds 350
        }
    }

    if ($CtrlClick -ne "") {
        foreach ($c in $CtrlClick.Split(";")) {
            if ($c.Trim() -eq "") { continue }
            $p = Convert-Point $handle $c $lw $lh
            Key-Down "ctrl"
            Start-Sleep -Milliseconds 60
            [void][ShotWin32]::SetCursorPos($p.X, $p.Y)
            Start-Sleep -Milliseconds 120
            [ShotWin32]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 60
            [ShotWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
            Start-Sleep -Milliseconds 90
            Key-Up "ctrl"
            Start-Sleep -Milliseconds 280
        }
    }

    if ($KeysAfterDrag -ne "") {
        foreach ($combo in $KeysAfterDrag.Split(";")) {
            if ($combo.Trim() -eq "") { continue }
            Send-Combo $combo
            Start-Sleep -Milliseconds 260
        }
    }

    if ($HoldDrag -eq "" -and $ParkMouse -ne "") {
        $pm = Convert-Point $handle $ParkMouse $lw $lh
        [void][ShotWin32]::SetCursorPos($pm.X, $pm.Y)
        Start-Sleep -Milliseconds 260
    }
    Start-Sleep -Milliseconds $WaitAfterMs
    $m = Get-ClientMetrics $handle
    Write-Output ("metrics W={0} H={1} X={2} Y={3} types={4},{5}" -f $m.W, $m.H, $m.X, $m.Y, $m.W.GetType().Name, $m.H.GetType().Name)
    $bitmap = New-Object System.Drawing.Bitmap([int]$m.W, [int]$m.H)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen($m.X, $m.Y, 0, 0, $bitmap.Size)
        $bitmap.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $graphics.Dispose(); $bitmap.Dispose()
    }
    Write-Output ("saved {0} client={1}x{2}" -f $outPath, $m.W, $m.H)
} finally {
    if ($HoldDrag -ne "") {
        try { [ShotWin32]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero) } catch { }
    }
    if ($MidCopy -ne "") {
        try {
            $mc = $MidCopy.Split(">", 2)
            Remove-Item -LiteralPath $mc[1].Trim() -Force -ErrorAction SilentlyContinue
        } catch { }
    }
    if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
    Remove-Item -Force -ErrorAction SilentlyContinue $log, $err
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $env:EDITOR_SESSION
}

