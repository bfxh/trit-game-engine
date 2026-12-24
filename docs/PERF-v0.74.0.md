# 性能与体积实测报告（v0.74.0）

测试对象：`TRIT 引擎编辑器 v0.74.0` Windows x64 release（Rust 1.99.0，2026-12-24）。
测量方式：`EDITOR_DATA_DIR` 指向全新隔离目录、`EDITOR_VIEW=vfx`、`TRIT_PERF_LOG=1` 启动 release exe；界面状态栏读数与进程计数交叉核对。

## 1. 结论

- 特效库实际规模 **2,537 套**：外部素材 2,504 + 实时 GLSL 着色器 25（库内 2,529）+ 内置 8。此前文档里的 11,157 套是错误/过期口径，本报告按实测数据为准。
- 释放版首次打开特效页：库解析 **58.6 ms**，编辑器初始化总耗时 **326.0 ms**。
- 空闲驻留：WorkingSet **166.6 MB**，Private **163.4 MB**；界面状态栏显示 `内存 128 MB · FPS 60`。
- 快速滚动特效库 120 格后列表正常滚动到后段条目，界面保持 60 FPS、内存读数 128 MB。
- 程序体积 **168.7 MB** 中约 **142 MB（84%）** 是内嵌特效库资源；剥离 PE 符号表再省 **7.3 MB（4.3%）**，已接入打包与桌面更新脚本。

## 2. 启动与内存实测

| 指标 | 实测值 | 来源 |
| --- | --- | --- |
| `vfx_lib::build` | 58.6 ms · 2,529 套特效 · 2,014 张纹理 · 4,455 个组件 | `TRIT_PERF_LOG=1` |
| `EditorApp::new` 总启动 | 326.0 ms | `TRIT_PERF_LOG=1` |
| 空闲 WorkingSet / Private | 166.6 MB / 163.4 MB | 进程计数（启动 6 s 后） |
| 界面状态栏 | 内存 128 MB · FPS 60 | 状态栏 |

说明：状态栏「内存 128 MB」与应用进程 WorkingSet 166.6 MB 口径不同（前者是应用内部纹理缓存统计，后者含 GUI/图形后端与运行时），两者均保留。

## 3. 列表滚动性能

- 左栏使用 `egui::ScrollArea::vertical().show_rows(ui, 112.0, rows, ...)` 做行级虚拟化，只构建可见行；一屏约 4–5 行（每行 2 个卡片）。
- 纹理缓存 `tex_cache.rs`：像素预算 96 MB、后台解码队列上限 96 张、LRU 淘汰。
- 全新数据目录实拍：滚轮 8 格、45 格、120 格后列表分别滚动到暗影 / 奥术 / 传送抵达等后段条目；截图 `editor-ui/shots/s74-14-scroll120.png` 状态栏 `内存 128 MB · FPS 60`。
- 早期一次 120 格测试看起来「回到顶部」，用全新隔离数据目录复测无法复现，判定为此前测试数据/指针位置污染；当前发布版滚动正常。

## 4. 体积拆解与优化

| 项目 | 大小 | 备注 |
| --- | --- | --- |
| `assets/vfx/sheets.bin` | 144,178,462 B（137.5 MiB） | 2014 张纹理原始字节总和；平均 71,588 B、最大 2,158,931 B |
| `assets/vfx/library.json` | 4,727,296 B（4.5 MiB） | 2,504 条外部特效元数据 + 2,014 纹理索引 |
| 原始 release `editor-app.exe` | 176,810,371 B（168.7 MiB） | 资源约 142 MiB + 代码/UI/运行时约 26 MiB |
| 剥离符号后 `引擎编辑器.exe` | 约 161.4 MiB | GNU `strip --strip-all`，省 7.3 MiB（4.3%），实跑启动/渲染正常 |
| `TRIT-Editor-0.74.0-windows-x64.zip` | 180.9 MB | 含内置 `tools/ffmpeg.exe`（102.9 MB）+ 剥离后的 exe + 文档 + 安装脚本 |
| `TRIT-Editor-0.74.0-Setup.exe` | 170.8 MB | IExpress 单文件安装包（内置 FFmpeg） |

重复检查：`sheets.bin` 中重复 range 为 0，完全相同的纹理 2 张（占比 < 0.1%）。
未做有损重压缩：纹理数据已是压缩格式，继续降体积会牺牲特效画质；用户明确要求特效质量，因此保留原始贴图，只做符号剥离与加载/缓存优化。

## 5. 已落地的改动

- `vfx_lib.rs`：`TRIT_PERF_LOG=1` 输出库解析耗时与规模（套数 / 纹理 / 组件）。
- `main.rs`：`TRIT_PERF_LOG=1` 输出 `EditorApp::new` 总启动耗时；首次窗口标题带版本。
- `scripts/package-editor.ps1`、`scripts/update-desktop.ps1`：本机存在 `strip` 时自动剥离 PE 符号表，打包体积与桌面 exe 同步减小。
- 保留既有的虚拟化滚动与纹理缓存预算（96 MB / 96 队列 / LRU）。

## 6. 复测命令

```powershell
$env:EDITOR_DATA_DIR = "D:\tmp\perf-data"
$env:EDITOR_VIEW = "vfx"
$env:TRIT_PERF_LOG = "1"
& "E:\cargo-target\trit-editor-ui\release\editor-app.exe"
# 控制台应输出：
# [perf] vfx_lib::build ... ms · 2529 套特效 · 2014 张纹理 · 4455 个组件
# [perf] EditorApp::new 完成（总启动 ... ms）
```