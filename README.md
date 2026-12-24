# TRIT 游戏引擎

TRIT 游戏引擎与编辑器工作区（仓库：[`bfxh/trit-game-engine`](https://github.com/bfxh/trit-game-engine)）。

- **编辑器本体**：`editor-ui/`（独立 Cargo 工作区，Rust + egui / eframe），当前主产品。
- **可玩游戏窗口**：`trit-window/`，保留 Crystal Run 垂直切片、权威多人联机与资产作者工具。
- **资产烘焙**：`trit-cook-lssmj/`，产出运行时 cooked 资产。
- **桌面可执行文件**：`C:\Users\lbx13\Desktop\引擎编辑器.exe`（v0.90.0；可用 `更新桌面编辑器.cmd` 一键重建并更新）。
- **当前版本**：`v0.90.0`（见 [`VERSION`](VERSION) 与 [`CHANGELOG.md`](CHANGELOG.md)）。

## 目录结构

```text
.
├─ editor-ui/                 编辑器工作区（独立 workspace）
│  ├─ editor-app/             编辑器本体：场景 / 特效 / 动画·剪辑三工作区
│  │  ├─ src/                 业务源码（scene / vfx / vfx_render / shader_fx / anim_ui / ...）
│  │  └─ assets/              模型、舞台角色与特效库（library.json + sheets.bin，LFS）
│  ├─ editor-core/            无 UI 纯数据层：工程文档、动画、骨架、glTF
│  ├─ ui-kit/                 主题 / 液态玻璃 / 控件 / 动效设计系统
│  ├─ gallery/                UI 展览馆
│  ├─ shots/                  当前验收截图（v0.90.0 渲染分阶段耗时 s93、v0.89.0 渲染缩放 s92、v0.88.0 反射探针 s91、v0.87.0 大气雾 s90、v0.86.0 SSR + HDRI 旋转/亮度 s89、v0.85.0 HDRI s88、v0.84.0 IBL s87、v0.83.0 PCSS s86、v0.82.0 SSAO s85、v0.81.0 阴影 s84、v0.80.0 渲染后处理 s83、v0.79.0 地图/素材库 s82）；shots/archive/ 为历史轮次截图
│  ├─ scripts/                实拍脚本（shot-editor.ps1）与特效库转换脚本（vfx-build/）
│  └─ README.md               完整开发记录（最新 §93：v0.90.0 渲染分阶段耗时（性能卡显示光栅/阴影图/SSAO/SSR/大气雾/后处理 6 段耗时）；§92：v0.89.0 渲染缩放（0.5–1.0 内部渲染分辨率，0.5 档 53.2→17.2 ms）；§91：v0.88.0 反射探针（6 面场景捕获 → 64×32 环境贴图驱动 IBL 漫反射 / 高光反射）；§90：v0.87.0 大气雾（距离雾 + 指数高度衰减 + 太阳前向散射）；§89：v0.86.0 屏幕空间反射 SSR / HDRI 旋转与亮度；§88：v0.85.0 HDRI 环境贴图 / .hdr 解析 + 天空背景 + 预滤波 mip + 辐照度图；§87：v0.84.0 程序化 IBL 环境光 / 天空渐变 + 太阳光斑；§86：v0.83.0 PCSS 接触硬化软阴影 / 16 样本遮挡搜索；§85：v0.82.0 SSAO 环境光遮蔽 / 12 样本半球 + 3×3 模糊；§84：v0.81.0 主光方向阴影 / 3×3 PCF；§83：v0.80.0 渲染后处理 / 右栏「渲染」页；§82：v0.79.0 地图生成 / 素材库登记 / .blend 头 / VFX 懒加载）
├─ trit-window/               游戏窗口 / 联机 / 资产工具（旧 Studio 界面已迁出并归档）
├─ trit-cook-lssmj/           资产烘焙工具与导入器
├─ assets/                    运行期内容：场景、模型、动画、插件、预制体、视频等
├─ scripts/                   检查 / 打包脚本（package-editor.ps1、update-desktop.ps1 等）
├─ tools/                     贴图生成脚本；本地预编译导入器 exe 不入库
├─ docs/                      设计文档与历史存档（PERF-v0.74.0.md、LEGACY-trit-window.md 等）
├─ dist/                      本地产出：发布目录 / ZIP / Setup.exe（不入库）
├─ CHANGELOG.md / VERSION     更新日志与当前版本号
└─ Cargo.toml                 根 workspace（trit-window / trit-cook-lssmj）
```

旧 `trit-window` 内的 Studio 双进程界面与 `trit-studio` 薄壳已删除并归档在仓库外 `../archive/`：
`old-studio-ui-trit-window-2026-12-21.zip`、`thin-egui-shell-trit-studio-2026-12-21.zip`。

## 运行

### 编辑器

```powershell
cd editor-ui
cargo run -p editor-app
```

或直接双击桌面 `引擎编辑器.exe`。窗口默认 1440×900，最小 1100×680。

### UI 展览馆

```powershell
cd editor-ui
cargo run -p gallery
```

### 可玩游戏窗口

```powershell
cargo run -p trit-window
```

默认 `TRIT_WINDOW_MODE=scene`（通用 `trit_scene::Scene` 垂直切片），`TRIT_WINDOW_MODE=world` 切换旧 `World` 路径。

## 编辑器现状（2026-12-24）

- **场景工作区**：接真实内核 `trit-editor::SceneDocument` / `trit-scene`，支持实体增删改、撤销重做、保存、内容拆分、舞台模型替换、插件与预制体。
- **渲染后处理（v0.80.0）**：场景视口走线性 HDR 软件光栅化 + 后处理（曝光 / 泛光 / 暗角 / ACES 色调映射 / 透明·暮色·夜空背景），右栏第 5 页「渲染」提供 4 个预设与实时参数，随 `ui.toml` 落盘。
- **渲染分阶段耗时（v0.90.0）**：右栏「性能」卡显示上次渲染的 6 段耗时（光栅 / 阴影图 / SSAO / SSR / 大气雾 / 后处理，ms，合计不含天空预填与场景准备）：全开 + 缩放 1.0 时合计 40.2 ms（光栅 12.7 · 阴影图 4.4 · SSAO 5.8 · SSR 1.9 · 雾 4.4 · 后处理 10.9），缩放 0.5 时合计 14.9 ms（阴影图 4.5 不随分辨率降）。
- **渲染缩放（v0.89.0）**：右栏「性能」卡新增「渲染缩放」0.5–1.0（默认 1.0）：视口内部按 `宽×高×缩放` 渲染，再用线性纹理采样放大到显示尺寸；缩略图 / 探针捕获 / 导出不受影响；HUD「渲染 宽×高」显示实际内部分辨率；实测 0.5 档 790×620 → 395×310、53.2 ms → 17.2 ms（约 3.1×）。
- **反射探针（v0.88.0）**：从探针位置（默认 (0,1600,0) mm ≈ 水晶簇中心）捕获 6 面 48×48 简版场景视图，重投影成 64×32 等距柱状环境（预滤波 mip + 32×16 辐照度）驱动所有物体的 IBL 漫反射 / 高光反射；天空背景与雾色仍走 HDRI / 程序化背景；场景 / 位置 / HDRI 参数不变时复用缓存（捕获约 7 ms）；右栏「反射探针」卡（开 / 关 + 位置 X/Y/Z + 捕获状态），默认关。
- **大气雾（v0.87.0）**：几何像素专用距离雾 + 指数高度衰减（特征高度 5 m，沿视线解析积分）+ 主光前向散射；雾色取 HDRI 地平线（16×9 网格双线性，无 HDRI 用暮色地平线）；右栏「大气雾」卡（开 / 关 + 密度 0–2.0 + 高度衰减 0–1.0 + 太阳散射 0–1.0），默认关（电影预设开 0.55 / 0.50 / 0.65）。
- **屏幕空间反射 SSR + HDRI 旋转 / 亮度（v0.86.0）**：光栅化新增每像素材质缓冲（粗糙度 / 金属度），`apply_ssr` 对光滑 / 金属表面（粗糙度 ≤ 0.8）沿深度缓冲步进 ≤44 步反射屏幕内可见几何（Fresnel × (1−粗糙度)² 权重、3×3 平滑、屏幕边缘 / 距离渐隐；右栏「屏幕空间反射（SSR）」卡开 / 关 + 强度 0–1.0）；「环境光（IBL）」卡新增「旋转 0–360°」（对齐 HDRI 太阳与主光）与「亮度 0.1–8.0」（只缩放 HDRI 天空与环境光）。
- **HDRI 环境贴图（v0.85.0）**：解析 Radiance `.hdr`（RGBE 新式 RLE / 未压缩行，等距柱状），加载时建预滤波 mip 链（高光按粗糙度取层）与 32×16 余弦辐照度图（漫反射）；HDRI 天空直接当视口背景（半分辨率取样 + 双线性放大），拖 `.hdr` 进窗口即用；右栏「环境光（IBL）」卡加 HDRI 路径 + 示例 / 清除 + 加载状态；示例资产 `assets/hdri/golden_hour.hdr`（1 张 1024×512）。
- **IBL 环境光（v0.84.0）**：程序化天空环境光（地面反弹 / 暮色地平 / 蓝天顶 + 主光太阳光斑）；漫反射接环境辐照，高光按粗糙度采样环境反射 × Fresnel；右栏「渲染」页新增「环境光（IBL）」卡（开 / 关 + 强度 0–2.0），参数进渲染缓存指纹并随 `ui.toml` 落盘。
- **PCSS 接触硬化软阴影（v0.83.0）**：主光阴影从固定 3×3 PCF 升级为 PCSS（16 样本 Vogel 盘遮挡搜索 + 自适应半径 PCF）；`shadow_softness` 0–1 控制光源角半径（0 = 锐利 3×3 PCF），靠近遮挡物锐、越远越柔；右栏「阴影」卡新增「软阴影」滑块，参数进渲染缓存指纹并随 `ui.toml` 落盘。
- **环境光遮蔽（v0.82.0）**：屏幕空间 SSAO（`apply_ssao`）——全分辨率深度 + 视空间法线缓冲，每像素 12 个半球样本 + 3×3 盒式模糊，半径随深度 `(z×0.018).clamp(150,1600) mm`，按非自发光权重乘进 HDR（发光水晶不受影响）；右栏「渲染」页新增「环境光遮蔽（SSAO）」卡（开 / 关 + 强度 0–1.0），参数进渲染缓存指纹并随 `ui.toml` 落盘。
- **实时阴影（v0.81.0）**：主光方向光 1024² 正交深度图 + 斜率 bias + 3×3 PCF 软阴影，只压主光直射（漫反射 / 高光），环境光与补光不动；右栏「渲染」页新增「阴影」卡（开 / 关 + 强度 0–1.0），阴影开关与强度进入渲染缓存指纹并随 `ui.toml` 落盘。
- **特效工作区**：内置 8 套 + 外部库 2,547 套 + 25 套实时 GLSL 着色器 = 2,580 套（懒加载）；默认网格视图直接看缩略图，分类含写实 / 二次元 / 风格化 / 着色器等。
- **着色器实时特效（§73）**：25 套独立 GLSL（相位护盾 / 传送门 / 等离子球 / 极光帷幕 / 熔岩地脉 / 霜环爆裂 / 黑洞引力 / 冲击波 / 时空扭曲 / 赛博故障 / 全息投影 / 能量光束 / 星云涌动 / 烈焰漩涡 / 闪电风暴 / 符文法阵 / 粒子星尘 / 神圣光环 / 湮灭裂隙 / 水波折射 / 毒雾领域 / 水晶棱镜 / 脉冲力场 / 火焰喷射 / 日冕爆发），视口与缩略图实时渲染，右栏可调强度 / 细节 / 扭曲。
- **动画 / 剪辑工作区**：多轨道时间线、关键帧与曲线、片段拆分 / 裁剪 / 淡入淡出 / 变速 / 倒放 / 导出（PNG 序列帧 + GIF）、3D 骨架与 glTF 导入导出；视觉特效与动画仍走 `editor-core` 原型数据为主。
- **视频导出（v0.74.0）**：特效导出面板支持 GIF / PNG 序列帧 / **MP4（H.264）** / **WebM（VP9）**；分辨率预设（视口原尺寸 / 1080p / 720p / 竖屏 1080×1920 / 方形 1080×1080）、帧率 12/24/30 fps、码率 4/8/16/30 Mbps，FFmpeg 自动检测或手填路径；取消会中止管道并清理半成品。
- **性能实测（v0.74.0）**：release 版特效库解析 58.6 ms（2,529 套库内特效 / 2,014 纹理 / 4,455 组件），编辑器总启动 326.0 ms；空闲 WorkingSet 166.6 MB、界面 128 MB · FPS 60；滚轮 120 格保持 60 FPS。详见 [`docs/PERF-v0.74.0.md`](docs/PERF-v0.74.0.md)。
- **内容拆分深水区（v0.74.1）**：材质可按左/右/上/下半反复对半切（四分之一显示 `左25–50%`，不再误报「左半」），顶栏下拉 / 视口右键 / 右栏「位置与大小」三条入口都能切与还原；拆出组件后可「只保留此组件」，隐藏后顶部常驻「显示全部组件」chip、右键首项、Esc 三种恢复方式；「导入模型…」可把舞台建模换成自定义 `.glb/.obj` 并持久化。
- **第 77 轮审计（v0.74.2）**：导出 GIF / PNG / 视频帧不再烙进顶部 Toast（导出期间隐藏 Toast，进度由导出面板显示）；右栏内容拆分小图按真实 UV 矩形精确高亮（四分之一显示窄竖条，不再是整格），文案改为「高亮区域」；撤销/重做、拆层继承、多选、着色器、持久化与裁切区右键菜单回归通过。
- **换贴图（v0.75.0）**：视口右键「换贴图（PNG）…」/ 右栏「位置与大小 → 组件贴图」可用任意透明底 PNG 替换当前组件原材质（整套或拆出来的单层）；保持原色与宽高比，仍支持裁切、缩放/旋转、淡入淡出、混合模式与导出；可撤销、可「还原原贴图」、保存重启后保留；着色器特效无贴图。

更多功能与逐轮记录见 [`editor-ui/README.md`](editor-ui/README.md) 与 [`CHANGELOG.md`](CHANGELOG.md)。

## 打包与发布

```powershell
# 构建 release 并更新桌面「引擎编辑器.exe」（含符号剥离，约 163 MB）
pwsh -File scripts\update-desktop.ps1
# 或直接双击项目根的 更新桌面编辑器.cmd

# 生成完整发布包：dist\TRIT-Editor-0.90.0-windows-x64\ + ZIP + 单文件 Setup.exe（内置 FFmpeg）
pwsh -File scripts\package-editor.ps1
```

- 单文件 `dist\TRIT-Editor-0.90.0-Setup.exe`：双击安装到 `%LOCALAPPDATA%\Programs\TRIT Editor`，创建桌面与开始菜单快捷方式，附带卸载脚本；安装后首次启动自动找到 `tools\ffmpeg.exe`。
- 也可解压 ZIP 后双击 `安装引擎编辑器.cmd`，或直接运行 `引擎编辑器.exe`。
- 脚本在资源管理器双击启动（无终端环境变量）时会自动补齐本机 `D:\cargo-home` / `E:\cargo-target\trit-editor-ui` / 工具链默认值。

## 验证

```powershell
cd editor-ui
cargo check -p editor-app --tests --offline   # 0 warning
cargo test  -p editor-app --offline           # 188 passed / 1 ignored（v0.90.0 基线）
cargo build -p editor-app --release --offline
```

根 workspace 构建：`cargo check --workspace --offline`。

## 文档

- [`editor-ui/README.md`](editor-ui/README.md)：编辑器完整开发记录（§1–§93）。
- [`CHANGELOG.md`](CHANGELOG.md)：版本更新日志（当前 v0.90.0：渲染分阶段耗时剖析（性能卡 6 段耗时）；v0.89.0：渲染缩放（半分辨率性能档，HUD 53.2→17.2 ms）；v0.88.0：反射探针（6 面场景捕获 → 环境贴图驱动 IBL）；v0.87.0：大气雾（距离雾 + 指数高度衰减 + 太阳前向散射）；v0.86.0：屏幕空间反射 SSR + HDRI 旋转/亮度；v0.85.0：HDRI 环境贴图；v0.84.0：程序化 IBL 环境光；v0.83.0：PCSS 接触硬化软阴影；v0.82.0：SSAO 环境光遮蔽 / 12 样本半球 + 3×3 模糊；v0.81.0：主光方向阴影 / 3×3 PCF；v0.80.0：渲染后处理管线 / 右栏「渲染」页；v0.79.0：地图生成 / 素材库路径登记 / .blend 头 / VFX 懒加载）。
- [`docs/PERF-v0.74.0.md`](docs/PERF-v0.74.0.md)：v0.74.0 性能与体积实测报告。
- [`editor-ui/shots/`](editor-ui/shots)：当前验收截图（`s93-*.png` + `s92-*.png` + `s91-*.png` + `s90-*.png` + `s89-*.png` + `s88-*.png` + `s87-*.png` + `s86-*.png` + `s85-*.png` + `s84-*.png` + `s83-*.png` + `s82-*.png` 等，历史截图归档在 `shots/archive/`）；历史截图在 `editor-ui/shots/archive/`。
- [`docs/LEGACY-trit-window.md`](docs/LEGACY-trit-window.md)：旧版可玩窗口 / 旧 Studio / 联机与资产链路说明（历史）。
- [`docs/GUI_LIQUID_GLASS_PLAN.md`](docs/GUI_LIQUID_GLASS_PLAN.md)：旧 Liquid Glass 计划与校正记录（历史）。