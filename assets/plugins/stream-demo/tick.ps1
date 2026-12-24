# stream-demo 示例插件脚本：每 interval_ms 毫秒打一行，共 lines 行（来自插件设置 TRIT_SET_LINES / TRIT_SET_INTERVAL_MS）。
# 用来演示「异步流式输出 + 运行中取消」：编辑器底栏「输出」页会逐行出现 tick 1/12、tick 2/12 …
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8

$n = 40
if ($env:TRIT_SET_LINES) { try { $n = [int]$env:TRIT_SET_LINES } catch { $n = 40 } }
$ms = 150
if ($env:TRIT_SET_INTERVAL_MS) { try { $ms = [int]$env:TRIT_SET_INTERVAL_MS } catch { $ms = 150 } }
if ($n -lt 1) { $n = 1 }
if ($n -gt 200) { $n = 200 }
if ($ms -lt 20) { $ms = 20 }
if ($ms -gt 5000) { $ms = 5000 }

Write-Output ("stream-demo · 每 " + $ms + " ms 打一行 · 共 " + $n + " 行")
for ($i = 1; $i -le $n; $i++) {
    Write-Output ("tick " + $i + "/" + $n)
    Start-Sleep -Milliseconds $ms
}
Write-Output "done"
exit 0