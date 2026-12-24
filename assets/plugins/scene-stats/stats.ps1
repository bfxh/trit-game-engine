# scene-stats 示例插件脚本：读编辑器传进来的 TRIT_SCENE_FILE（当前场景工作副本），
# 数实体 / 组件并列出组件名 Top N（N 来自插件设置 top_n → 环境变量 TRIT_SET_TOP_N，默认 6），
# 结果打到 stdout → 编辑器底栏「输出」页。
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8

$topN = 6
if ($env:TRIT_SET_TOP_N) {
    try { $topN = [int]$env:TRIT_SET_TOP_N } catch { $topN = 6 }
}
if ($topN -lt 1) { $topN = 1 }
if ($topN -gt 50) { $topN = 50 }

$f = $env:TRIT_SCENE_FILE
if (-not $f -or -not (Test-Path -LiteralPath $f)) {
    Write-Output "scene-stats: 找不到场景文件（TRIT_SCENE_FILE=$f）"
    exit 1
}
$name = Split-Path -Leaf $f
$entities = 0
$components = 0
$counts = @{}
foreach ($line in Get-Content -LiteralPath $f -Encoding UTF8) {
    if ($line -match '^entity (\d+)\s*$') { $entities++ }
    elseif ($line -match '^component ([a-z0-9_.\-]+) ') {
        $components++
        $cn = $Matches[1]
        if ($counts.ContainsKey($cn)) { $counts[$cn]++ } else { $counts[$cn] = 1 }
    }
}
Write-Output ("scene-stats · " + $name + " · 实体 " + $entities + " 个 · 组件 " + $components + " 个 · Top " + $topN)
$top = $counts.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First $topN
foreach ($e in $top) { Write-Output ("  " + $e.Name + " × " + $e.Value) }
exit 0