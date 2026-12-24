# TRIT 游戏引擎

TRIT 游戏引擎与编辑器工作区（仓库：[`bfxh/trit-game-engine`](https://github.com/bfxh/trit-game-engine)）。

- **编辑器本体**：`editor-ui/`（独立 Cargo 工作区，Rust + egui / eframe），当前主产品。
- **可玩游戏窗口**：`trit-window/`，保留 Crystal Run 垂直切片、权威多人联机与资产作者工具。
- **资产烘焙**：`trit-cook-lssmj/`，产出运行时 cooked 资产。
- **桌面可执行文件**：`C:\Users\lbx13\Desktop\引擎编辑器.exe`。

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
│  ├─ shots/                  当前验收截图（§73 着色器）；shots/archive/ 为历史轮次截图
│  ├─ scripts/                实拍脚本（shot-editor.ps1 等）
│  └─ README.md               完整开发记录（最新 §73：25 套实时 GLSL 着色器特效）
├─ trit-window/               游戏窗口 / 联机 / 资产工具（旧 Studio 界面已迁出并归档）
├─ trit-cook-lssmj/           资产烘焙工具与导入器
├─ assets/                    运行期内容：场景、模型、动画、插件、预制体、视频等
├─ scripts/                   检查 / 打包 / 性能预算脚本
├─ tools/                     贴图生成脚本；本地预编译导入器 exe 不入库
├─ docs/                      设计文档与历史存档（LEGACY-trit-window.md 为旧版说明）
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
- **特效工作区**：内置 8 套 + 外部库 2,504 套 + 25 套实时 GLSL 着色器 = 2,537 套；默认网格视图直接看缩略图，分类含写实 / 二次元 / 风格化 / 着色器等。
- **着色器实时特效（§73）**：25 套独立 GLSL（相位护盾 / 传送门 / 等离子球 / 极光帷幕 / 熔岩地脉 / 霜环爆裂 / 黑洞引力 / 冲击波 / 时空扭曲 / 赛博故障 / 全息投影 / 能量光束 / 星云涌动 / 烈焰漩涡 / 闪电风暴 / 符文法阵 / 粒子星尘 / 神圣光环 / 湮灭裂隙 / 水波折射 / 毒雾领域 / 水晶棱镜 / 脉冲力场 / 火焰喷射 / 日冕爆发），视口与缩略图实时渲染，右栏可调强度 / 细节 / 扭曲。
- **动画 / 剪辑工作区**：多轨道时间线、关键帧与曲线、片段拆分 / 裁剪 / 淡入淡出 / 变速 / 倒放 / 导出（PNG 序列帧 + GIF）、3D 骨架与 glTF 导入导出；视觉特效与动画仍走 `editor-core` 原型数据为主。

更多功能与逐轮记录见 [`editor-ui/README.md`](editor-ui/README.md)。

## 验证

```powershell
cd editor-ui
cargo check -p editor-app --tests --offline   # 0 warning
cargo test  -p editor-app --offline           # 148 passed / 1 ignored（§73 基线）
cargo build -p editor-app --release --offline
```

根 workspace 构建：`cargo check --workspace --offline`。

## 文档

- [`editor-ui/README.md`](editor-ui/README.md)：编辑器完整开发记录（§1–§73）。
- [`editor-ui/shots/`](editor-ui/shots)：当前验收截图；历史截图在 `editor-ui/shots/archive/`。
- [`docs/LEGACY-trit-window.md`](docs/LEGACY-trit-window.md)：旧版可玩窗口 / 旧 Studio / 联机与资产链路说明（历史）。
- [`docs/GUI_LIQUID_GLASS_PLAN.md`](docs/GUI_LIQUID_GLASS_PLAN.md)：旧 Liquid Glass 计划与校正记录（历史）。