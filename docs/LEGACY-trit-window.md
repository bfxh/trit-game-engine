# 历史存档：旧版 trit-window 可玩窗口 Demo 与旧 Studio 说明

> 本文件为 2026-12-24 文件整理时从根 `README.md` 移出的历史说明（原 `trit-app` 时期），仅作存档；当前架构与运行方式见仓库根 `README.md` 与 `editor-ui/README.md`。

## 旧说明原文

> **2026-12-21 更新：编辑器 UI 换成 `editor-ui/`（原 r13 暖铜完整版，用户选定）。** 旧 `trit-window` 里的 Studio 界面（双进程宿主 / Liquid Glass 面板 / 动画组时间线 / 展台等）已全部删除，存档在 `..\archive\old-studio-ui-trit-window-2026-12-21.zip`；中途做过的三面板薄壳 `trit-studio` 已弃用并移出 `50-app`，存档在 `..\archive\thin-egui-shell-trit-studio-2026-12-21.zip`。新编辑器是独立 crate 工作区 `editor-ui/`（`ui-kit` + `editor-core` + `editor-app` + `gallery`，`Cargo.toml` 为独立 workspace）：场景工作区已接真实内核 `trit-editor::SceneDocument` / `trit-scene`（打开 `assets/scenes/crystal_slice.scene` 的临时工作副本，20 实体 / 131 组件，增删改、撤销重做、保存都走内核命令）；特效 / 动画工作区暂走 `editor-core` 原型数据。`trit-window` 只保留可玩游戏窗口、联机 / 服务端与资产作者工具，编辑器 UI 与游戏进程分开。
>
> 新编辑器运行：`cd editor-ui && cargo run -p editor-app`（默认 exe 构建产物在 `E:\cargo-target\trit-editor-ui` 时可直接跑 `editor-app.exe`）。

## 旧版说明（历史）：可玩窗口 Demo

独立应用壳，不放进引擎仓。winit 负责窗口，LSSMJ 负责三维场景、HUD 与交换链，`trit-runtime` 负责固定步帧循环、相机驱动和帧提交。默认运行**通用 `trit_scene::Scene` 垂直切片**：`trit-scene-runtime` 以 60Hz 固定步驱动系统/资源/计时器，`trit-cook-lssmj` 提供 cooked 资产与热重载，`trit-save`/`trit-replay` 提供运行时检查点存档和确定性回放，`trit-audio` 提供无设备的空间事件混音；`trit-netsvc`/`trit-secure`/`trit-netcode` 提供 TLS + PSK/密码认证、可靠 UDP、组件命令预测与租约重连的权威多人联机；同时保留原始 `trit_world::World` Crystal Run 路径和旧 `SceneDemo`/`crystal_run.scene`，共用同一窗口、LSSMJ 后端和 UI。

## 依赖前提

- `trit-window/Cargo.toml` 与 `trit-cook-lssmj/Cargo.toml` 的引擎/LSSMJ 依赖全部以公开 GitHub git 依赖固定版本：
  - 引擎 `https://github.com/bfxh/trit-engine.git` rev `273bbb1e233f6ff074062239992bcaa5d010d210`
  - LSSMJ `https://github.com/bfxh/LSSMJ.git` rev `598da419e7c5649e8a74206b5b697f9f9108221a`（`lssmj-view` v2.0.0 + `lssmj-assets` / `lssmj-glass` / `lssmj-scene-wgpu` / `lssmj-ui` / `lssmj-surface` / `lssmj-view-cpu`）
- 不需要本地 `../30-engine` 或 `D:/KF/LSSMJ-window` 检出；若本机 git 全局把 `https://github.com/` 改写成 SSH，请设置 `CARGO_NET_GIT_FETCH_WITH_CLI=true`。`pyproject`/缓存外首次构建需要联网克隆上述两个公开仓库，之后 `CARGO_NET_OFFLINE=true` 可离线复跑。
- 引擎路径/LSSMJ worktree 的详细实现说明保留在 README 后文与 `docs/` 中，仅作历史与设计背景。

## 运行

```powershell
cd "C:\Users\lbx13\Doubao\chats\2026-12-01\new-chat-12\50-app"
cargo run -p trit-window
```

`Crystal Run`：60 秒内收集 8 个发光晶体。默认 `TRIT_WINDOW_MODE=scene` 由通用 `trit_scene::Scene` + `trit-scene-runtime` 垂直切片驱动（`assets/scenes/crystal_slice.scene`，20 实体：基础 17 实体 + 3 个巡逻蒙皮哨兵）；`TRIT_WINDOW_MODE=world` 启动保留的旧 `World` 路径。运行中可在暂停菜单点击 `SWITCH TO WORLD DEMO` / `SWITCH TO GENERIC SCENE`，或暂停时按 `M` 切换模式（切换会重载并重新开始）。

**独立引擎工具（编辑器 UI 与 3D 视口/渲染进程分离）**：编辑器采用**宿主 UI 进程 + 独立 3D 视口进程**双进程架构（不是把编辑器 UI 画进游戏/渲染进程里）：

```powershell
# 先构建两个二进制（trit-studio 会自动拉起同目录的 trit-studio-viewport）
cargo build -p trit-window --bin trit-studio --bin trit-studio-viewport
cargo run -p trit-window --bin trit-studio
```

- **`trit-studio` = 编辑器宿主进程（UI 在游戏/渲染进程外面）**：默认 1280×800 桌面式编辑器窗口，**不渲染 3D 场景**；Liquid Glass 是宿主 UI 的视觉语言（顶栏/物资栏/检查器/视口外框/动画组 5 块真实 `lssmj-glass` 面板浮在石墨色背景上）。布局：顶部全局搜索 + `编辑/展台` + `低动效`；左侧统一物资栏（角色/模型/外观/动作/贴图/展台 + 扫描模型）；中间 `场景视口 Scene Viewport · 独立渲染进程` 玻璃外框；右侧角色/展台检查器；底部 **动画组 Animation Sequencer** 非线编时间线。
- **`trit-studio-viewport` = 独立 3D 视口/渲染进程**：由宿主在自身 GPU 初始化完成后启动（串行化两进程 GPU 初始化避免并发 OOM），独立 winit 窗口 + `SceneWgpuBackend` + `Runtime`；加载 cooked 资产与 `assets/imported_models/*.glb`、做 GPU 蒙皮/模型缩放/3D 点选拖动/镜头环绕；**不包含任何编辑器面板 UI**，只在视口内画极简选中框/坐标轴/角色标签与一行按键提示。
- **跨进程链路**：`trit-studio-viewport` 在 stdout 逐行输出 `ViewportEvent`（`ready{hwnd,pid}` / `select_actor` / `actor_moved` / `camera_changed` / `wheel_scale` / `key` / `error`），宿主在 stdin 逐行发送 `HostCommand`（`sync{actors,camera,selected_actor,anim_time_s,showcase,allow_drag}` / `reload_models` / `shutdown`）；Windows 上宿主用 `SetParent`/`SetWindowPos`（`viewport_embed.rs` + `windows-sys`）把视口窗口嵌入中央视口矩形并随布局移动缩放，视口进程在 stdin EOF/`shutdown` 时自动退出；宿主启动日志 `viewport embedded: host_hwnd=... child_hwnd=...`。
- **动画组（类剪辑时间线，UI 在宿主进程）**：
  - 轨道：`角色骨骼`（Skeletal clips，驱动 GPU 蒙皮 clip 0 时间）、`主角变换`（Transform 关键帧：位置/朝向/缩放）、`镜头环绕`（Camera 关键帧）；默认包：3 段裁剪到 1.8s 的 `SentinelSway` 骨骼剪辑（起点 0/2.2/4.4s）、5 关键帧主角变换剪辑（0.4–5.6s）、5 关键帧 8s 环绕镜头剪辑；
  - 时间线（两行头部：传输行 + 编辑工具行）：第一行标题/传输/时间码；第二行只留常用控件 `撤销 / 重做 / 分割 / +关键帧 / -关键帧 / 曲线`（轨道/曲线编辑模式切换）、`吸附 开/关`、`更多`，右侧为状态提示（`已选 N 关键帧` 或 `滚轮平移 · Ctrl+滚轮缩放 · 右键菜单`）；设置游标后第二行临时出现 `清除游标 x.xxs`，选中重叠剪辑时出现 `混合 <曲线>`。**`更多` 溢出面板**（不透明纯黑内容面板，向下展开在时间线区域内）按 `文件`（保存 / 读取）、`剪辑`（复制 / 删除 / +角色 / +音频 / +视频）、`工具`（波纹 / 滚动 / 滑移 / 滑动）、`吸附源`（网格 / 关键帧 / 播放头 / 游标）、`视图`（缩小 / 放大 / 适应 / 左移 / 右移）五行收纳其余全部控件，面板内按钮即原工具栏按钮（工具/吸附源带激活态），点击即执行并关闭面板，点击面板外/失焦/滚轮/右键关闭。视图支持 **Ctrl+滚轮以指针时间为锚缩放（跨度 0.25s–全长时间线）、滚轮或 `<` `>` 平移、`适应` 复位**；刻度尺按当前视图自动切换主/次刻度与标签（0.02s..100s 步进），轨道区按次刻度画淡色网格（吸附网格即当前可见次刻度），片段/关键帧按视图映射并裁剪到轨道窗口，播放时播放头超出视图自动跟随；支持**拖动播放头 scrub、拖动剪辑移动（0.05s 吸附）、拖右边缘裁剪（骨骼片段上限为源时长，其余最短 0.2s）、`分割`（播放头须位于选中片段内部两侧 ≥0.1s：骨骼片段拆成两段独立片段；变换/镜头片段在分割点自动补边界关键帧保持运动连续，右半段选中并命名 `… (2)`）、`+关键帧`（选中变换/镜头片段且播放头在片段内时，把当前 Studio 姿态/相机写入播放头位置，0.02s 内吸附更新）、拖动关键帧（单键或框选多键整组移动，限制在相邻未选关键帧与片段边界之间）**；
  - 传输：`|<` 回零、`播放/暂停`、`循环`、`0.5x/1x/2x`、时间码 `mm:ss.cc / mm:ss.cc`；播放/拖时间轴时宿主采样序列 → 更新 `StudioState`（骨骼时钟/角色变换/镜头）→ `Sync` 发给视口进程；暂停时可在视口自由拖动角色或环绕镜头（供 `+关键帧` 记录当前姿态），不会被时间线覆盖；
  - **多选、批量移动/删除与吸附**：`空白轨道拖动` 框选（矩形只选中落在框内的关键帧，跨轨道有效；按住 `Shift` 可在片段上直接拖出加选框、`Shift+点击` 切换单个关键帧加减选）；选中关键帧显示金色方框+金色十字，第二行右侧提示显示 `已选 N 关键帧`；拖动任一已选关键帧时整组以同一时间差刚性移动（保持组内相对偏移，按未选中邻居与片段边界夹取，不穿过未选关键帧）；`-关键帧` 或 `Delete` 批量删除选中关键帧（每片段至少保留 1 个，跨片段一次撤销）；**吸附源**：`网格`（当前刻度尺次刻度，全长视图 0.5s）、`关键帧`（其它未选关键帧，排除正在拖动的键）、`播放头`、`游标`，阈值 8px 换算为秒（全长视图约 0.083s），距离相同时优先级 `播放头 > 游标 > 关键帧 > 网格`；吸附生效时显示绿色竖线 + 顶部胶囊 `吸附 · 源 时间`（松手后保留约 1.5s）并在状态栏提示；**游标标记**通过右键菜单放置在任意时间（青色竖线 + `游标 x.xxs` 胶囊，第二行出现 `清除游标 x.xxs` 可一键清除），游标/吸附/选择状态为宿主 UI 状态不写入 JSON；
  - **右键上下文菜单**：在时间尺/轨道/轨道头右键打开（不移动播放头）；右键关键帧会选中它（已在多选中则保留多选），右键片段主体会选中该片段；菜单项：`删除选中关键帧 (N)`、`全选关键帧 (T)`、`清空关键帧选择 (N)`、`分割剪辑`、`在播放头处加关键帧`、`复制剪辑`、`删除剪辑`、`在 x.xxs 设置播放头`、`在 x.xxs 设置游标标记`、`清除游标标记`（不可用项置灰）；左键点击菜单项执行，点击菜单外/再次右键/滚轮/`Esc` 关闭（第一次点击只关闭菜单）。菜单通过引擎新增的 **overlay HUD 层**（`lssmj-scene-wgpu::SceneWgpuBackend::set_ui_overlay`：在基础 HUD 字形之后先画自身矩形再画自身字形）绘制，因此不透明菜单与吸附/游标胶囊能完整遮住底层时间线文字；
  - **曲线编辑器（Graph Editor，v2）**：时间线第二行 `曲线` 按钮切换到图形曲线视图；自动选中变换/镜头片段（若当前是骨骼片段则回退到首个可编辑片段）。顶部频道条 `X / Y / Z / 朝向 / 缩放`（镜头为 `目标X/Y/Z / 朝向 / 俯仰 / 距离`）+ 插值模式条 `直线 / 阶梯 / 缓动 / 贝塞尔`，右侧读数显示当前频道、关键帧数与播放头。**默认直线插值（相邻关键帧之间为直线段，即「那个点改成直线」）**；选中关键帧可切换 阶梯（保持左值）/ 缓动（smoothstep）/ 贝塞尔（每频道独立切线手柄）。曲线点可上下左右拖动同时改时间与数值（时间吸附沿用四类吸附点，排除自身），`Shift+点击` 多选点后批量切换插值；贝塞尔关键帧显示蓝色入/出切线手柄，拖动手柄修改 `[in_t, in_v, out_t, out_v]`（时间限制在相邻关键帧内）。每次拖点/拖手柄/切模式各记一步撤销；`interp` 与 `handles` 写入 `trit-animation 1` JSON（缺省时可省略，旧文件按直线加载）；
  - **多 clip 交叉混合（Crossfade，非线性曲线 + 双 clip 骨骼姿态混合）**：同一轨道上允许片段重叠；进入剪辑的 `fade_curve`（`linear` 默认 / `smooth` / `ease_in` / `ease_out`，省略 linear 不写盘）同时决定两侧斜坡：后段权重 × curve(u)、前段权重 × curve(1-u)，多段重叠归一化。`transform` 按权重混合位置/朝向/缩放（同角色多段与跨轨道累加归一化）；`camera` 按权重混合目标/朝向/俯仰/距离；`skeleton` 取权重最高的两个片段（权重接近时较早片段为 A）并把两段各自 clip-local 时钟 + `weight_b` 经 `Sync.anim_blend` 下发视口，视口调用引擎 `SceneWgpuBackend::set_pose_blends`，`lssmj-scene-wgpu` 为每个 `(time_a, time_b)` 组上传“调色板 A + 调色板 B”（每个蒙皮模型最多 8 组/帧），主通道与 CSM 阴影蒙皮着色器按 `(1-w)·A + w·B` 混合矩阵后做 LBS/法线/切线（`ModelInstance` 新增 `pose_a_base/pose_b_base/pose_mix` 顶点属性，`frame_data_hash` 纳入姿态字段）。轨道重叠区显示交叉混合带与胶囊：骨架轨 `姿态混合·<曲线> A xx% ⇄ B xx%`，其它轨 `交叉混合·<曲线> A xx% ⇄ B xx%`（过窄时回退短标签/小字号）；选中存在重叠的剪辑时第二行出现 `混合 <曲线>` 按钮，按 `直线→平滑→缓入→缓出→直线` 循环并显示状态 `交叉混合曲线: <曲线>`。实测：复制 `SentinelSway · 2` 后在 4.4–5.8s 与 `SentinelSway · 3` 重叠，播放头 5.1s → `姿态混合·平滑 A 50% ⇄ B 50%`，视口嵌入正常、无 wgpu 错误；
  - **波纹 / 滚动 / 滑移剪辑工具**：`更多 → 工具` 里的 `波纹 / 滚动 / 滑移` 互斥工具按钮（再次点击/切换其它工具回到普通；工具为宿主内存态）。`波纹`：拖动片段右边缘在裁剪同时按实际 delta 平移同轨后续片段（保持间隙、夹取到时间线末尾；把手高亮青色），状态 `波纹剪辑 · 结束 x.xxs (±d.dds)`；`滚动`：拖动两条相邻且首尾相接片段（≤0.02s）的接缝手柄（青色竖线 + 白色菱形），左片段时长与右片段起点/时长同步变化，右片段内容保持时间线对齐（skeleton `source_in_s += delta mod source_duration`，transform/camera 以新入点重定基并补 0 时刻边界键），状态 `滚动剪辑 · 接缝 x.xxs (±d.dds)`；`滑移`：拖动片段主体不改变起止/时长，只移动源内容（skeleton `source_in_s = (source_in_s - delta) mod source_duration` 环绕，波形相位随动并显示 `源 +x.xxs` 徽标；关键帧片段在末键早于片段末尾时右移全部键并补首值边界键，无余量则不动），状态 `滑移剪辑 · 源偏移 x.xxs (±d.dds)`。`source_in_s` 参与采样、分割续接与 JSON 校验；关键帧裁剪/滚动重定基丢弃越界键并在新边界补采样键，保证 `trit-animation 1` 始终可保存/读取。实测：波纹把 `SentinelSway · 1` 从 1.8s 缩到 1.0s（后续片段左移 0.8s）→ 把 `SentinelSway · 2` 移到 1.0s 相接 → 滚动接缝到 1.3s（clip1 出现 `源 +0.30s`、波形偏相）→ 滑移 +0.5s（`源 +1.80s`），三步状态分别显示 `波纹剪辑 · 结束 1.00s (-0.80s)`、`滚动剪辑 · 接缝 1.30s (+0.30s)`、`滑移剪辑 · 源偏移 1.80s (+0.50s)`，每步可撤销；
  - **UI 自适应与 Liquid Glass 视觉升级（引擎 + 游戏一起）**：宿主与游戏都支持 `TRIT_WINDOW_SIZE=WxH`（720..2560 × 480..1600；默认宿主 1280×800 / 游戏 800×600）用于多尺寸验收。宿主 `host_layout` 改为双轴适配 `scale = min(height/600, width/960)`，窄高窗口不再挤压中央视口；视口标题按可用宽度在完整/短标题/缩放下自适应并裁剪到左侧 56%，右侧状态独立裁剪不再重叠；时间线行内提示在宽度不足时自动隐藏；角色检查器帮助区高度受限并留出圆角安全边距，标题/提示过长自动截断（如 `在底部动画组时间线编辑`），窄窗口不再超出玻璃面板。游戏窗口 `stage_layout` 改为 `min(height/600, width/800)`，并接入真实 **Liquid Glass HUD**：顶部信息卡与底部按键卡是 `lssmj-glass` 面板（squircle 圆角、强边缘光、折射、彩色内扫光），HUD 只在其上绘制文字/发光进度条；分数/时间/标题/提示/状态行按宽度自动缩放或截断；暂停时隐藏全部游戏 HUD 文本、只压暗玻璃暂停卡之外的区域，暂停面板为独立玻璃大卡 + 半透明深蓝主题（青色边框/高亮，毛玻璃后可见模糊的 3D 场景），控件高度按窗口高度缩放、模式行超宽截断而非缩成不可读、`CALLSIGN (IME)` 为纯 ASCII 标签；
  - **全界面 UI 自适应 / 越界重叠 / 玻璃质感审计（本轮收尾）**：逐尺寸审计宿主/视口/游戏三套界面并修复残留问题——① **视口 HUD**：8×8 位图字形低于 1.0 时像素行会坍缩成重影，因此 chrome 可缩到 0.75 但字形不低于 1.0；角色标签固定 1.35×（放不下先换紧凑写法 `Actor #1 x0 y1600 1.5x -18deg`，仍放不下再降 1.0× 并截断），**标签位置按 chrome 面板避让**（`place_readout` 依次尝试角色上方/下方/右侧/左侧并跳过与头部胶囊/工具栏/统计/坐标轴/底部胶囊相交的候选，仍放不下则按 0.85/0.7 缩字，全部冲突则不画），底部操作提示放不下时退化为短句 `拖拽移动`（而不是被裁掉半个字），选中框/坐标轴地标最小 0.75×，标签带深色底与描边；单测 `viewport_hud_text_stays_legible_and_inside_bounds` 与 `readout_chips_never_cover_chrome_plates` 覆盖 160×100..1400×800 的宽度/高度/可读字号与面板避让；② **宿主**：角色卡与展台动作面板按可用高度纵向 fit（`0.78..1.0`），1280×800 / 1600×600 等矮窗口底部 `复制角色/删除角色`、`一步操作` 完整收在玻璃圆角内，时间线状态裁剪宽度改为 `width*0.44-24s`；`layouts_fit_narrow_short_and_large_windows` 覆盖 720×480..1920×1080（面板边界、视口内容 ≥160×100、可见轨 ≥3、轨道宽 ≥220、曲线图高 ≥20、工具栏行不越界）；③ **游戏暂停菜单**：不再叠加 `ui.panel` 的平铺深色填充与直角外框，改由 `GlassCanvas` 独占圆角玻璃底板，全部控件内缩到圆角安全区（`game_pause_layout`：水平 inset 10–18px、底部 `bottom_pad` 10–16px），`现场手册` 改为带边框的内嵌滚动视口并留底部安全边距，不再被卡片底边切字；640×480 / 800×600 可用高度不足时隐藏手册只保留控件并截断模式行；单测 `game_pause_card_content_clears_glass_edges_and_manual_scroll_fits` 与 `game_hud_panels_fit_supported_window_sizes` 覆盖 640×480 / 800×600 / 1024×768 / 1280×720 / 1920×1080；
  - **引擎光效（液态玻璃着色器）**：`glass.wgsl` 在体色上叠加斜向内部高光扫光（冷蓝→紫色）与边缘内侧冷色辉光，边缘高光改为随法线变化的虹彩（蓝→紫）并增加顶部左上的软镜面弧光；宿主 5 块玻璃面板使用独立调校的 `GlassStyle`（`squircle 0.35`、模糊 28px/饱和 1.35、透镜厚度 0.72/折射率 1.50/色散 1.2px、边缘宽 1.8/强度 1.35/内发光 0.26、阴影 30px），按面板给予细微色调差异；按钮/选择芯片增加外发光环与顶部高光，面板增加顶部高光线与冷色角标——整体更接近 iOS 26 清透发光玻璃，同时文字亮度/描边对比度提高；
  - **撤销/重做与 JSON 持久化**：第二行 `撤销 / 重做`（`Ctrl+Z` / `Ctrl+Y`，64 步快照；每次拖动/按钮编辑只记一步，拖动从首次实际移动才开始记录，单击/框选/Shift 点选不产生空撤销步，播放/scrub/缩放平移视图/选择/游标/菜单不记步）+ `更多 → 文件` 的 `保存 / 读取`（`Ctrl+S` / `Ctrl+O`，读写 `assets/animations/studio_sequence.motion.json`；启动时若文件存在自动读取并严格校验，失败保留当前时间线并提示错误）；单/多关键帧拖动、批量删除、`分割` / `+关键帧` / `-关键帧` 各自产生一步可撤销快照；契约见 [docs/ANIMATION_CONTRACT.md](docs/ANIMATION_CONTRACT.md)（`schema: "trit-animation 1"`，轨道/剪辑类型 `skeleton/transform/camera`、关键帧排序/范围校验、id 唯一性、读取重建 `next_id`）；
  - 验证：播放到 1.72s 时视口角色上升/放大/转向、镜头随关键帧移动、检查器数值同步（`X 0 Y 1871 1.67x +6°`）；scrub 到 4.5s（`X -442 Y 1702 1.42x -30°`）；剪辑移动 + 关键帧拖动 + 右边缘裁剪后橙色片段右移并变短且关键帧位置同步变化（状态 `移动 1 个关键帧 (+0.36s)`）；实机点击 `撤销` 后片段恢复原位置、`重做` 再次移动；点击 `保存` 写入 `assets/animations/studio_sequence.motion.json`（5.4 KB，`schema: "trit-animation 1"`），单元测试覆盖撤销/重做、保存/读取往返与损坏文件拒绝；
  - **时间线专业编辑实测**：Ctrl+滚轮 2 档 → `时间线视图 1.21s – 6.59s（跨度 5.38s）`（刻度 2s..6s，片段按视图裁剪）；滚轮平移 → `2.02s – 7.39s`；点击 `+`×2 + `>` → `3.12s – 7.51s（跨度 4.39s）`，`适应` 恢复 `0–8s`；在 2.4s 点 `分割` → 橙色片段拆成 `0.4–2.4s` / `2.4–5.6s` 两段、分割点出现边界关键帧、右段选中、角色采样 `X 335 Y 1729 1.58x +25°`；在 3.5s 视口拖动主角到 `X 2184 Y 674 1.47x +13°` 后点 `+关键帧` → 片段新增关键帧并显示 `已在 3.50s 记录关键帧`，新键自动选中呈金色；点 `-关键帧` → `已删除 1 个关键帧`、角色回到插值姿态 `X 178 Y 1647 1.47x +13°`；点 `撤销` → 关键帧与姿态 `X 2184 Y 674` 一并恢复；
  - **多选/吸附/菜单实测**：空白轨道拖动（480,660 → 900,775）框选 4 个关键帧（变换 3.0s/4.3s + 镜头 2.4s/4.8s）→ `框选: 已选 4 个关键帧`，4 键金色选中且不移动播放头；播放头 3.5s 时拖动选中组 +0.5s → `移动 4 个关键帧 · 吸附 播放头`，绿色吸附线 + `吸附 · 播放头 3.50s` 胶囊，变换键落到 3.5s/4.8s、镜头键落到 2.9s/5.3s，角色 `X 620 Y 1600 1.50x +42°`；`-关键帧` 批量删除 → `已删除 4 个关键帧`（变换 5→3 键、镜头 5→3 键），撤销一步全部恢复；单键拖动分别命中 `吸附 · 网格 2.50s`（1.7s 键拖到 2.5s 网格线）、`吸附 · 关键帧 2.40s`（1.7s 键对齐镜头 2.4s 键）、`吸附 · 游标 2.85s`（右键菜单在 2.85s 设置游标后把镜头 2.4s 键拖到游标）；右键 3.0s 关键帧打开不透明上下文菜单（全部菜单项按上下文启用/置灰），菜单点击 `设置游标标记`、`全选关键帧`、`删除选中关键帧` 均由单测与实机验证；单元测试覆盖框选/Shift 加减选/整组夹取/批量删除、四类吸附源与开关/排除已选键、右键菜单开关与动作、多选整组吸附拖动与撤销链；
  - **曲线/交叉混合/自适应实测**：曲线编辑器默认频道路径为直线段（截图 `studio-host-curve-linear.png`：Y 频道 5 键由直线段连接，选中键时 `直线` 芯片高亮）；对 1.7s 键切换 `贝塞尔` 后可见入/出手柄，拖出动手柄至 `0.67s / +39.2`（状态 `曲线手柄 · 出手柄 0.67s / +39.2`，截图 `studio-host-curve-bezier.png`）曲线在 1.7–3.0s 段形成平滑拱起；单测覆盖 直线/阶梯/缓动/贝塞尔 采样、手柄读写、频道值写入、JSON 往返与旧文件缺省直线。交叉混合实测：选中主角变换片段 → 点 `复制` → 副本自动落入 2.8–8.0s 与原件 0.4–5.6s 重叠 → 播放头拖到 4.2s，显示 `交叉混合 A 50% ⇄ B 50%`，角色采样 `X -192 Y 1785 1.54x -9°`（两段各自采样的 50/50 平均）；单测验证 1.0/2.0/3.0/4.0/5.0s 的 transform 与 camera 混合值及权重。宿主在 1280×800 / 1024×700 / 900×760 / 720×520 真实场景重拍，全部面板/文本在界内且无重叠，720×520 曲线视图与 640×480 暂停菜单也完整显示；游戏在 800×600 / 1024×768 / 640×480 实机截图为同一套 Liquid Glass HUD（顶部/底部玻璃卡片 + 发光进度条 + 自适应文字），1024×768 与 640×480 暂停菜单为独立圆角玻璃大卡，控件/内嵌滚动手册均在卡片安全区内、不溢出。双 clip 姿态混合 + 非线性交叉曲线 + 波纹/滚动/滑移实机重拍见 `studio-host-crossfade-curve.png`、`studio-host-edit-ripple.png`、`studio-host-edit-roll.png`、`studio-host-edit-slip.png`。
- **界面布局（大厂式 3D 优先、单步操作）**：
- **界面布局（大厂式 3D 优先、单步操作）**：
  - **顶部液态玻璃栏**：`TRIT 3D 引擎` 品牌、`编辑 / 展台` 模式切换、**全局搜索框**（点击后直接键盘输入，支持中英文/标签模糊过滤、`×` 清空、焦点高亮、输入任意非快捷键字符自动聚焦搜索）、`低动效` 无障碍开关；
  - **左侧液态玻璃栏（物资 Assets）**：统一物资库，按 `角色 Character / 外观 Appearance / 动作 Action / 贴图 Texture / 展台 3D Stage` 分区并支持滚轮滚动（共 25 项：4 个 3D 角色模板、8 个发光外观、6 个动效预设、素材库 PNG 贴图、3 套 3D 展台构图）；**所有物资一步生效**——点角色/贴图直接放入 3D 场景并选中；点外观直接应用给当前角色；点动作直接给当前角色绑定并播放（展台模式下打开动效时间轴）；点展台一步载入 3D 展陈构图并进入展台模式；贴图行带真实缩略图（前景 `UiImage` 叠加层）；
  - **中间完整 3D 画面**：纯黑舞台 + 真实引擎实例渲染（主角宝石蓝晶体哨兵 + 两个伙伴 + 3 个背景氛围晶体在玻璃面板后被模糊折射）；**角色聚焦操作**——点击 3D 角色选中（选中框 + XYZ 变换轴 + 名称/坐标/缩放/朝向浮标），**按住拖动移动**、**滚轮缩放**、**Q/E 旋转**、`Del` 删除、`Ctrl+D` 复制、`Esc` 取消选择；点击空白取消选择；
  - **右侧液态玻璃上下文卡片**：编辑模式显示当前角色卡——`位置 X / 高度 Y / 缩放 Size / 朝向 Yaw` 滑条、8 个外观色块一键换色、动作绑定状态 + `重播 / 循环 / 清除`、`复制角色 / 删除角色` 与一步操作提示；展台模式显示展台概览，或点击动作后显示 **动作展台**（6 个预设、循环/`0.5x / 1x / 2x`/重播、`时间轴 Timeline` 逐帧 scrub、柱状曲线图 + 1.0 目标线 + 播放头、弹簧 `响应 Response` / `阻尼 Damping` 滑条、实时值/速度/进度读数），低动效开启时停止循环并立即到终值；
  - **底部液态玻璃状态条**：一行显示最近一步操作结果（如“已将动作 Snappy 绑定到 主角 · 宝石蓝晶体哨兵”“已将外观 琥珀 应用到 …”“已导入模型 sentinel_guard · 3 关节 · 自动适配缩放 1.50x”）、3D 物体数量、当前模式与低动效状态。
- **模型导入（本轮新增）**：左侧物资栏新增 `模型 Models` 分区与 `扫描模型` 按钮——自动扫描 `assets/models/*.glb`（其中 `crystal_sentinel.glb` 识别为内置 cooked model id 1）与 `assets/imported_models/*.glb`；把任意 `.glb` 拖入窗口即可运行时导入（`lssmj-assets::ModelAsset::from_glb` 严格校验单网格 GLB 2.0，≤64 MiB，成功后复制到 `assets/imported_models/` 持久化）。每个导入模型自动分配 model id 与 8 套外观材质（分别绑定同一模型，点击外观色块直接换色），点一下模型物资即放入 3D 场景并按包围盒自动适配缩放；左侧示例模型：内置 `crystal_sentinel`（骨骼 3 关节 / SentinelSway 2.0s）、导入 `prism_toy`（静态 6 顶点 8 三角面）、导入 `sentinel_guard`（骨骼 3 关节 / SentinelSway 2.0s）。宿主监听 `import_revision`（拖放 `.glb` 到宿主窗口 / 点「扫描模型」/ 工具栏导入）→ 把导入模型+材质写入磁盘并发送 `reload_models`；**视口进程**重新扫描同一目录，把导入模型 + 8 材质插入 cooked `AssetLibrary` 克隆后 `backend.apply_assets` 重建 GPU 缓存（模型/材质 id 由两侧确定性扫描一致分配）。
- **骨骼动画播放（由宿主动画组驱动）**：角色卡显示模型/骨骼信息（clip 0 名称、时长、关节数、顶点数）并提示在底部动画组编辑；播放/scrub 由宿主时间线采样，经 `Sync.anim_time_s` 发给视口进程，视口每帧 `backend.set_animation_time(anim_time_s)` 驱动 GPU 蒙皮 palette（`ModelAsset::gpu_skin_frame` 采样 clip 0）。静态模型（如 `prism_toy`）显示 `静态模型 · N 顶点 · M 三角面 · 无骨骼动画`。
- **相机环绕视角（在视口进程内）**：`右键拖动` 环绕（yaw/pitch，pitch 限制 -75°..70°）、`中键拖动` 平移、`Ctrl+滚轮` 缩放（1400–18000 mm，展台/未选角色时普通滚轮也缩放）、`F` 聚焦选中角色、`R` 复位；视口进程维护 `ViewportCamera`，每次变化发 `camera_changed` 给宿主，宿主更新检查器/时间线并回传 `Sync`；镜头眼位/朝向通过 `PointerSample` 同步运行时 `CameraDrive`，点选/投影/拖动/选中框全部基于相机基向量，任意环绕角度下命中与拖动准确。
- **模型缩放修复（引擎级）**：`trit-view-adapter::shape_hint` 提供 `with_model_scale/model_scale`（占用 `InstanceSpec.flags` 位 1..7 的对数缩放提示，code 0=1.0，范围 0.0625..16，保留 bit0 与位 8..32 旧形状提示），`lssmj-scene-wgpu` 的 `ModelInstance` 增加 `scale: f32`（GPU 布局 48 字节，`@location(9) scale`），静态/蒙皮/阴影顶点着色器在旋转前乘以该缩放；宿主 `viewport_actors` 输出最终缩放（含动作弹跳倍率），视口进程用 `shape_hint::with_model_scale(0, scale)` 写入实例 flags，角色缩放滑条范围 0.1–6.0 真实作用于模型。
- **3D 与展台动效**：
  - **默认编辑场景**：主角居中（可直接拖动/缩放/旋转），2 个伙伴可通过左侧角色一键加入，3 个背景氛围晶体分布在玻璃面板后方提供液态玻璃模糊色彩；
  - **展台模式**：3 套 3D 展陈构图（经典展台 5 个展品 / 环形轨道 6 个 / 双星聚焦 5 个，另加 3 个背景氛围晶体）一键切换，展品缓慢自转；点击左侧动效预设后在 3D 展台上实时驱动选中展品的缩放/升降/朝向（弹簧过冲可见），右侧同步时间轴与曲线；
  - **引擎动效核心 `lssmj-glass::motion`**：`MotionPresetId`（Quick 140ms / Standard 240ms / Emphasized 420ms 曲线 + Snappy / Gentle / Bouncy 弹簧）、`SpringState` 固定 1/240s 子步半隐式欧拉积分、`MotionEngine`（确定性 `update(dt)`、可中断/反向并保留弹簧速度、`time_scale`、`paused`、ping-pong `looped`、`reduce_motion` 立即跳到终值、`sample(progress)` 纯采样）、`sample_motion/sample_motion_with`；`trit-studio` 每帧调用 `StudioState::advance(dt)` 驱动角色动作与展台动效；
  - **AI JSON 契约与 CLI（保留）**：`docs/MEDIA_AI_CONTRACT.md` 定义 `trit-media-editor 1` 状态文档与 `EditorOp` 操作集；`trit-media-cli` 可由脚本/AI 对贴图/多图层/蒙版/特效/图层组状态做校验、修改、烘焙与导出（`--dry-run` 仅校验与内存烘焙）。贴图资产在 3D 编辑器中作为“物资”一键生成 3D 道具，不再占用独立 2D 工作区界面。
- `TRIT_WINDOW_FRAMES=N` 支持自动退出验收（输出 `VALIDATION ... mode=studio workspace=Edit|Showcase`）。

| 输入 | 行为 |
| --- | --- |
| WASD | 平面移动（应用层运动规则，不调用物理求解）；相机位置写入切片资源 `input.camera_mm` 供 `PickupSystem` 判定 |
| 鼠标 | 相机 yaw/pitch（同时更新空间音频听者朝向） |
| Space | 暂停/恢复（暂停时继续渲染 HUD 覆盖层） |
| R | 重新开始当前模式 |
| M | 暂停时在通用场景与 World 两种 demo 间切换 |
| F5 / F9 | 场景模式：运行时检查点快速存档 / 快速读档（`<data_dir>/saves/quick`，保留 3 代） |
| F6 / F7 | 场景模式：开始/停止回放录制 / 校验上次录制（逐固定步摘要对比，包含相机脚本钩子） |
| F10 | 场景模式：重新 cook `assets/cook.project` 并立即强制热重载 cooked 资产 |
| F8 | 联机模式：主动断开传输并走一次租约自动重连（验证会话恢复）；离线模式无操作 |
| Esc / 关闭窗口 | 退出 |
| 失焦 | 自动暂停，恢复焦点后继续 |
| 暂停菜单 | 离线：RESUME / 模式切换 / SAVE (F5) / LOAD (F9) / RESTART / QUIT；联机：隐藏切换/存读档/重开（保留 RESUME/QUIT）；DIRECTIONAL SHADOWS 复选框；MOUSE SENSITIVITY / BLOOM STRENGTH 滑条；呼号文本框支持选区、Shift 选区扩展、Ctrl+A/C/X/V（应用内会话剪贴板）；Tab/Enter 键盘导航。联机时 R/M/F5/F6/F7 会提示 `OFFLINE ONLY`，世界由服务端持续推进，Space 仅本地暂停视角/输入。 |

第 60 帧自动从 800×600 resize 到 1024×768。设置 `TRIT_WINDOW_FRAMES=N` 可在 N 帧后自动退出，便于 CI；`TRIT_WINDOW_DATA_DIR` 隔离日志/自动存档/cooked 运行时存档目录。

材质纹理在 `assets/textures/`（floor/stone/crystal），由 `tools/make_textures.js` 确定性生成，并由 `assets/cook.project` 烹饪为带校验的 `assets/cooked/manifest.txt` 与内容寻址产物库 `assets/cooked/store`（PNG 纹理 id 1..3、GLB 模型 id 1、材质清单 asset id 1/2/10..17）；场景同时使用数字 `render.asset` 与 `model`/`texture` GUID 引用，运行时维护引用计数。晶体与哨兵使用 `assets/models/crystal_sentinel.glb`（带两骨蒙皮与循环动画的通用 GLB 网格），按切片时钟驱动的动画时间做 GPU 蒙皮；场景先渲染到 `Rgba16Float` HDR 目标，再经泛光、曝光、暗角、颗粒和 ACES 合成，HUD 在后处理后叠加。

暂停菜单包含可点击/键盘导航按钮、两个滑条、复选框、任务进度、呼号文本框（winit IME 预编辑/提交）和可滚轮滚动的富文本手册（混合颜色/字号/下划线/删除线/背景）。

## 垂直切片（`slice.rs` / `slice_audio.rs` / `assets.rs`）

- **固定步场景运行时**：`SliceSession` 持有 `trit_scene_runtime::SceneRuntime`（60Hz，`STEP_NS`），带积累器与螺旋保护（每帧最多 `SLICE_MAX_STEPS=8` 步）；系统按阶段执行：`PatrolSystem`（`patrol.*` 组件沿绝对仿真时钟轨道移动并朝切线偏航）、`SpinSystem`（`spin.rate_mdeg_s` 绕 +Y 自转）、`PickupSystem`（按 `input.camera_mm` 与 `collect.radius_mm` 水平距离拾取 `collectible`，通过延迟 `Commands::despawn` 删除并发出 `slice.collect` / `game.won` 事件）、`PulseSystem`（`pulse` 周期计时器，有私有状态并实现 `save_state`/`load_state`，写入 checkpoint v2 的 `system_states`）、`MissionSystem`（`level` 单次计时器到期发出 `game.lost`）。
- **运行时存档**：`trit_save::SceneRuntimeSaveLibrary` 多代槽位；退出/重开不受影响。游戏内自动存档在同目录 `autosave` 槽位保存运行时检查点（含已删除晶体、资源、计时器、事件队列和有状态系统）；崩溃恢复优先加载 `saves/autosave` 检查点，若不可用则把旧 `autosave.txt` 的分数/剩余时间直接回填到切片（删除前 N 个晶体、重建 `level` 计时器并把仿真时钟推进到对应时间）。F5/F9 写入/读取 `save`/`load` 槽位 `quick`。
- **确定性回放**：`SceneRuntimeReplayRecorder::step_with` 记录每步相机位置（外部输入钩子落在帧摘要内）；`verify_last_replay` 在全新挂载相同调度/系统的运行时上用 `SceneRuntimeReplay::play_with` 回放相机脚本并逐帧对比摘要，返回帧数/是否干净/首个分歧帧/最终摘要。回放可经 `SceneRuntimeReplay::to_bytes` 编码。
- **Cooked 资产与 GUID 引用**：`assets::build_cook_project`/`cook_demo_assets`/`cook_project` 使用 `trit_assets::ProjectConfig` + `trit-cook` + `combined_registry`（5 个内置 importer + LSSMJ `image.png`/`model.glb`）；启动用 `CookedAssetRuntime::new` 校验缓存产物，场景引用经 `validate_scene_asset_refs`/`resolve_scene_asset_value` 解析（`render.asset` 支持正整数、GUID 或规范十进制文本），拾取/读档/热重载后以 `acquire`/`release` 同步引用计数；热重载在 `poll_and_apply_to_backend` 中先让后端接受新库再原子提交，失败保留旧库/旧 generation 并记录错误，F10 重新 cook 后用 `reload_now_and_apply` 强制切换。
- **无设备空间音频**：`SliceAudio` 包装 `trit_audio::SceneAudio`，注册 5 个合成 PCM clip（`sentinel_hum`、`collect`、`pulse`、`win`、`lose`）；3 个哨兵的 `audio.loop` 组件在启动/读档时各建一个循环空间 voice，每帧把听者设为相机位置/朝向并调用 `move_voice` 跟随哨兵世界坐标；拾取/脉冲/胜负事件入队后 `flush_events` 做距离衰减、声像与优先级抢占，`render` 每帧渲染一小块 PCM 到内部缓冲并统计活动 voice 数/峰值/削波；不打开任何音频设备。
- **渲染/UI/输入接线**：每帧先用旧 `Runtime` 相机推进切片固定步，处理事件触发音频，建立 LSSMJ 实例（`slice.instances` 解析 GUID/数字 `render.asset`，哨兵巡逻偏航与晶体自转写入 `rotation_q30`），再把实例提交给现有 `Runtime::frame_with_input_dt`/`SceneWgpuBackend`；`set_animation_time` 使用切片仿真时钟；HUD 显示 `TICK / ENT / REFS / AUDIO voices / ASSETS generation` 与最近操作状态；暂停菜单提供 SAVE/LOAD 按钮和更新后的中英文手册。
- **作者程序**：`cargo run -p trit-window --bin author_slice` 会 cook `assets/cook.project`、原子保存 `assets/scenes/crystal_slice.scene`，并重新打开验证 20 实体/10 根/8 可收集/42 条引用全部解析；旧 `author_scene`/`crystal_run.scene`、`author_level`/`demo.trit` 保留。

## 权威多人联机（`net.rs` / `trit-slice-server`）

- **运行方式**：
  - 单窗口 Host（内嵌权威服务端 + 本地客户端）：`$env:TRIT_WINDOW_NET="host"; cargo run -p trit-window`，默认监听 `127.0.0.1:7700`（可用 `TRIT_WINDOW_NET_BIND` 覆盖），同时接受远程客户端；本机默认启用 direct UDP。
  - 第二客户端：`$env:TRIT_WINDOW_NET="client"; $env:TRIT_WINDOW_NET_ADDR="127.0.0.1:7700"; $env:TRIT_WINDOW_NET_USER="alice"; cargo run -p trit-window`；client 默认走 TLS，设置 `TRIT_WINDOW_NET_UDP=1` 且服务端启用 UDP 时走可靠 UDP（失败自动回落 TLS）。
  - 独立服务端：`cargo run -p trit-window --bin trit-slice-server -- --bind 127.0.0.1:7700 --udp-bind 127.0.0.1:0`（支持 `--cert/--key/--psk user:64hex/--password user:pass/--lease-ticks/--tick-interval-ns/--max-clients/--max-ticks/--run-ms/--shutdown-file/--log-file/--metrics-file/--help`；不传 `--cert/--key` 时使用 `assets/net/dev-cert.pem`/`dev-key.pem`，不传认证参数时接受 `pilot`/`alice`/`bob` + 开发 PSK）。
  - 环境变量：`TRIT_WINDOW_NET`（`host`/`client`）、`TRIT_WINDOW_NET_ADDR`、`TRIT_WINDOW_NET_BIND`、`TRIT_WINDOW_NET_USER`、`TRIT_WINDOW_NET_NAME`、`TRIT_WINDOW_NET_PSK`（64 hex）、`TRIT_WINDOW_NET_USERS`、`TRIT_WINDOW_NET_CERT`、`TRIT_WINDOW_NET_KEY`、`TRIT_WINDOW_NET_UDP`。`assets/net/dev-cert.pem`/`dev-key.pem` 是自签 `localhost`/`127.0.0.1` 开发证书，仅用于本地 demo。
- **权威服务端（`net.rs`）**：`build_multiplayer_runtime` 把 `crystal_slice.scene` 的层级烘焙为世界空间变换（晶体 `[x,1600,z]`、45° 雕塑子节点保留世界朝向），复用切片 `Patrol/Spin/Pickup/Pulse/Mission` 系统；`PickupSystem` 现在按所有带 `player.owner` 的已认领玩家实体位置拾取，并在 `game.won`/`game.lost` 后冻结；`net_state` 系统每 tick 把 `session-state` 实体的 `session.tick/collected/total/remaining_ns/won/lost/players/pulse` 组件写入场景，随快照复制。服务端预生成 `player.slot` 1..=16 的空槽位；`SliceInputHandler` 强制所有权/规范化输入：`player.owner` 必须等于认证 client id，`player.callsign` 必须为规范化文本，`render.asset`/`render.half_mm` 必须为玩家默认外观，`transform` 必须单位缩放、在场馆/高度范围内、完成激活（`player.spawned`）后每条命令位移 ≤ `NET_MAX_STEP_MM=500`；`RemoveComponent`/`UpsertEntity`/跨实体修改一律拒绝。租约过期的玩家槽位由 `reap_disconnected_players` 回收。
- **客户端（`NetClient` + `main.rs`）**：后台线程持有 `SceneClientService`（组件命令预测 `SceneComponentPredictionConfig`、自动/显式重连），连接后从加入快照找到 `player.slot == client_id` 的槽位，发送 6 条预测激活命令（owner/callsign/asset/half/transform/spawned），随后按相机位置/朝向以 ≤`NET_CLIENT_STEP_MM=350` 的步长持续发送预测 `transform` 命令；`poll_network_snapshot` 在渲染线程消费最新快照：`game_from_session_state` 同步 HUD 分数/计时/胜负，`SnapshotTracker` 由快照差异产生拾取/胜负/脉冲/哨兵循环音频事件（`SliceAudio::reset_loop_entries` + `advance_loop_positions` 无需本地 Scene），`snapshot_instances` 跳过本地玩家并渲染远端玩家（GLB 晶体外观）与场景；`local_mispredicted` 基于本地玩家预测变换变化统计，HUD 显示 `ONLINE #id TICK P CRYSTALS CMD ACK [MIS] UDP|TLS`。联机关闭本地存档/回放/自动存档；离线 3 个键保留。`F8` 可请求断开并验证租约重连。
- **测试**：`tests/multiplayer.rs` 5 项：运行时烘焙/输入校验/权威拾取/胜负冻结、`SnapshotTracker` 事件、双客户端预测移动 + 共享拾取 + 跨实体/越界作弊拒绝、`NetClient` 包装（后台线程、direct UDP、移动/旋转收敛、租约重连、过期槽位回收）、`trit-slice-server` 二进制 `--help`/真实客户端会话/优雅退出。

## 引擎级 Liquid Glass UI、动效引擎与双进程 3D 编辑器（`trit-studio` + `trit-studio-viewport`）

- **分层/进程边界**：
  - 引擎层 `D:/KF/LSSMJ-window/crates/lssmj-glass`：CPU 材质/效果栈模型（`GlassStyle`、6 效果层、4 个干净预设、`GlassQuality`、`GlassAccessibility`、`GlassCanvas/GlassSurface`）+ `motion` 动效引擎（6 预设、`SpringState`、`MotionEngine`、`sample_motion*`）。
  - 引擎渲染层 `lssmj-scene-wgpu`：`set_glass_ui` 玻璃通道（离线模糊金字塔 + SDF 着色器；内部斜向高光扫光/边缘虹彩/镜面弧光）、`set_ui_images`/`set_ui_foreground_images` 图片叠加层、`set_ui_overlay` overlay HUD 层（在基础 HUD 字形之后按「自身矩形 → 自身字形」再画一层，供不透明右键菜单/吸附/游标胶囊/交叉混合标签完整覆盖底层文字；优先使用 overlay 最新字形图集，顶点参与帧哈希）、GPU 蒙皮模型渲染与 `ModelInstance.scale`。
  - 编辑器宿主进程 `trit-window/src/bin/trit-studio.rs` + `editor_host.rs` + `studio.rs` + `studio_ui.rs`：**只跑编辑器 UI**（5 块 `GlassSurface` 面板 + HUD + 时间线），不加载/渲染 3D 场景；负责资产/模型导入、检查器、动画序列器、窗口嵌入与 IPC。
  - 独立视口/渲染进程 `trit-window/src/bin/trit-studio-viewport.rs` + `editor_protocol.rs` + `viewport_embed.rs`：独立 winit 窗口 + `SceneWgpuBackend` + `Runtime`，加载 cooked/导入资产并渲染 3D 场景，处理视口内鼠标/键盘，不包含编辑器面板 UI。
  - 动画序列器 `animation_sequence.rs`：纯数据/算法非线编模型（轨道/片段/关键帧/播放头/采样/编辑操作），宿主进程内运行（在游戏/渲染进程之外）。
- **宿主 UI 布局**：1280×800 默认窗口，`host_layout` 计算顶栏/资产栏/检查器/视口外框+子窗口内容矩形/底部动画组；`viewport_embed` 用 `windows-sys` `SetParent` + 去掉标题栏样式 + `SetWindowPos` 把视口进程窗口嵌进中央视口矩形；窗口缩放/布局变化时同步 `place_child`。视口进程 stdin EOF 或收到 `shutdown` 时退出。
- **宿主↔视口事件**：视口 `SelectActor/ActorMoved/CameraChanged/WheelScale/Key/Error` → 宿主更新 `StudioState`（选中/位置/相机/缩放手势转发/快捷键 Q/E/F/R/Delete/Ctrl+D/Tab/Space）→ 宿主每帧 `Sync` 下发最终演员姿态（含动作弹跳/展台旋转）、相机、选中、动画时钟、模式与是否允许拖动；视口在拖动/环绕期间本地先行更新保证顺滑，并忽略宿主回传的旧相机。
- **已验证**：
  - `lssmj-glass` 20 项；`lssmj-scene-wgpu` **71** 项 CPU 测试（16 GPU smoke 按需，含 `pose_blends_attach_per_instance_clocks_and_sanitise_inputs` 与 `ModelInstance` 80 字节四姿态 GPU 布局断言）；`trit-view-adapter shape_hint` 9 项；`trit-media` 32 项；`trit-window` lib **95** 项（含 `asset_editor` 7、`studio` 11、`exhibit` 7、`editor_protocol` 3、`animation_sequence` 16、`editor_host` 18、`video_lib` 2、`device_audio` 2：宿主布局边界（含 720×520 紧凑轨道/顶栏不重叠）、时间线几何映射、序列→Studio→视口事件联动、无子进程 UI 绘制、时间线指针拖动剪辑/裁剪/播放头、撤销重做与保存读取、缩放平移/分割/关键帧选中增删与撤销、框选多选与整组吸附拖动/批量删除、四类吸附源、右键上下文菜单与 overlay 绘制、曲线编辑器点位/模式/手柄拖动、自动钳制/曲线模板、波纹/滚动/滑移/滑动/全轨波纹/波纹删除、音频按钮与波形轨道、四段姿态混合、展馆模式与图标/组件/音频展品点击）；`trit-window` bin 测试含 `trit-gui` 2 项（MCP 初始化/工具列表/时间线往返 + 新工具往返）、`trit-window` 主程序 17 项、`trit-studio-viewport` 1 项；集成测试 `media_cli` 2、`multiplayer` 5、`slice_assets` 2、`trit-cook-lssmj` 73；app 总计 **197** 项测试通过。
  - 宿主 120 帧验收：`VALIDATION frames=120 submitted=120 failures=0 elapsed_ms=15752 final_size=1280x800 final_hash=2014dd21fe414a07 mode=studio-host glass_surfaces=5 import_revision=2 workspace=Edit viewport_pid=Some(31108) viewport_embedded=true`（宿主 HUD 含视口 PID 与异步事件，`final_hash` 每次运行会随 PID/时序变化，另一轮为 `b0c9a9e6098ef1c7`）；`TRIT_WINDOW_FRAMES=120` 退出时自动关闭视口子进程。
  - 实机跨进程验证：启动 `viewport embedded: host_hwnd=... child_hwnd=...`；在视口内左拖主角 → `Actor #1 X1513 Y952`、宿主检查器 `X 1513 / Y 952` 同步；右键环绕 → 背景晶体移动、主角保持轨道中心；宿主时间线播放 → 1.72s 时角色升起放大转向、镜头环绕、检查器同步（`X 0 Y 1871 1.67x +6°`）；scrub 4.5s → `X -442 Y 1702 1.42x -30°`；宿主搜索 `prism` 点击导入模型 → 视口出现 `Actor #5 X-950 Y1600 1.29x`（静态 prism_toy，8 套生成材质）；剪辑移动/关键帧拖动/右边缘裁剪/缩放平移/分割/关键帧增删撤销/框选多选/四类吸附/右键菜单/游标标记/批量删除/曲线编辑器/交叉混合生效；最新 UI 在 1280×800、1024×700、900×760、720×520 真实场景重拍确认 HUD 标签/提示、角色卡底部按钮、两行时间线 + `更多` 溢出面板与 720×520 曲线视图均无越界/重叠（1440×900 由布局测试覆盖）。
- **素材/合成/契约能力（保留）**：`trit-media`（PNG 编解码、裁剪、8 效果、8 预设、多图层 7 混合、Contain/Stretch、线性/径向/画笔/套索蒙版、4 图层组隔离合成、`CompositeCache`、`UndoStack`、`ImageLibrary`）+ `trit-media-editor 1` JSON 契约与 `trit-media-cli` 保留；动画时间线契约 `docs/ANIMATION_CONTRACT.md`（`trit-animation 1`）；贴图在宿主物资栏作为一键 3D 道具物资。
- **当前边界**：时间线已支持 `trit-animation 1` JSON 保存/读取、64 步撤销/重做、时间线缩放/平移/适应、片段分割、播放头处加关键帧、框选多选关键帧、批量移动/删除、四类吸附（网格/关键帧/播放头/游标）、游标标记、右键上下文菜单、曲线编辑器（直线/阶梯/缓动/贝塞尔/自动钳制 + 每频道手柄 + 六种曲线模板）、同轨道多 clip 非线性交叉混合（`fade_curve`）与**最多 4 段骨骼多姿态 GPU 混合**（`SampledSkeletonBlend.poses`、`PoseMix`/`set_pose_mixes`、四槽 palette，`ModelInstance` 80 字节，兼容旧 `PoseBlend`/A-B 协议）、波纹/滚动/滑移/**滑动（Slide）**剪辑、**跨轨波纹（Shift+波纹或 `ripple_trim_clip_all_tracks`）**、**波纹删除（右键菜单 / `ripple_delete_clip`）**、骨骼/音频 `source_in_s` 源偏移与**音频波形轨道**（`+音频` 按钮在独立音频轨添加 5 种内置合成 clip，绘制真实峰值波形，支持裁剪/波纹/滚动/滑移/分割/删除/JSON 校验；音频轨仅作为时间线媒体展示与数据模型，不驱动 3D 采样或时间线自动发声）；AI bridge `trit-gui` 扩展为 24 个工具（新增 `add_audio_clip`/`ripple_delete_clip`/`slide_clip`/`apply_curve_template`、`ripple_trim` 的 `all_tracks`、`auto_clamped` 插值、采样 `poses` 数组）。顶栏新增 **展馆（Exhibit）** 模式：切换时隐藏嵌入视口子窗口，宿主以三栏全 2D 展陈渲染（左分类+46 件展品列表+收藏/搜索，中预览舞台，右展品详情/参数/动作），包含 **图标馆**（12 个自有 24×24 矢量图标 + Icon Lab 尺寸/线宽/填充/多尺寸玻璃砖）、**组件馆**（8 类 Liquid Glass 组件 × 8 状态矩阵，点击格子切换高亮并显示状态说明）、**音频馆**（5 个合成音频波形/包络、触发/停止/循环/空间声像与峰值模拟）、材质馆（4 预设参数 + 应用）、动效馆（6 预设曲线/弹簧 + 重播/循环/倍速）、图片与 3D 展台。**视频导入/解码/时间线（v1.3）**：`trit-video` 解码真实 GIF/APNG/MJPEG·RGB AVI/Y4M，时间线新增 `video` 轨道与胶片缩略图、`+视频`、拖放导入、展馆 `视频馆` 实时预览；仍未做/仍不做：H.264/HEVC/AV1/VP9 等编码、MP4/MKV/WebM 容器、音视频同步解码/硬件加速与 AVI 音轨、独立 2D 图形画布工作区；材质馆提供预设参数展示与一键应用，不是任意 token 的独立玻璃参数编辑器；音频馆是无音频设备输出的静音波形/包络/空间模拟（真实音频输出仅在游戏窗口 `DeviceAudio`）；吸附仅作用于关键帧/曲线点时间拖动（片段移动沿用 0.05s 起点吸附，裁剪/波纹/滚动/滑移/滑动不吸附）；关键帧裁剪/滚动重定基会丢弃越界键并在新边界补采样键；GLB 导入遵循 `ModelAsset` 限制（单网格、单 skin、单缓冲、无 morph target/外部缓冲/Draco）。**引擎补全（v1.1）**：3D 物理求解器由 `30-engine/crates/trit-physics` 提供（零依赖、独立于旧 `trit-world`），真实音频设备输出由 `30-engine/crates/trit-audio-device`（Windows WASAPI 原始 COM FFI）接入游戏窗口 `DeviceAudio`，IK 求解器由 `trit-anim::{solve_ik_chain, solve_ik_chain_scene}` 提供，编辑器 AI bridge 由 `trit-gui`（MCP JSON-RPC 2.0 over stdio / 单次 CLI）提供，详见下方「引擎补全接入（v1.1）」与「时间线/展馆补全（v1.2）」。`

## 编辑器界面截图（宿主进程 UI + 独立 3D 视口进程，1280×800）

- [studio-host-editor.png](studio-host-editor.png)：默认桌面式编辑器宿主（1280×800 真实场景重拍，Liquid Glass 重做）——纯黑舞台上的液态玻璃面板（顶部受光、边缘亮线、抬起阴影），胶囊模式/搜索/工具栏与玻璃滑块圆旋钮、圆角高光调色板、圆角时间线轨道与渐变片段/菱形关键帧/胶囊播放头、嵌入视口圆角裁切；顶栏 `编辑 / 展台 / 展馆` + 自绘放大镜搜索胶囊 + `低动效`；底部两行动画组（传输/时间码 + 8 个常用编辑胶囊 + 右侧提示）
- [studio-host-timeline-more-popover.png](studio-host-timeline-more-popover.png)：点第二行 `更多` → 向下展开的不透明纯黑溢出面板（`文件 / 剪辑 / 工具 / 吸附源 / 视图` 五行，激活的吸附源与工具为受光玻璃胶囊），面板完整落在时间线区域内、不遮挡 `更多` 按钮
- [studio-host-drag.png](studio-host-drag.png)：在视口进程里拖动主角（`Actor #1 X1513 Y952`，宿主检查器 `X 1513 / Y 952` 实时同步）
- [studio-host-orbit.png](studio-host-orbit.png)：视口内右键环绕镜头（背景晶体随视角移动，主角保持轨道中心）
- [studio-host-play.png](studio-host-play.png)：时间线播放中（`00:01.72 / 00:08.00`，播放头推进、角色升起/放大/转向 `X 0 Y 1871 1.67x +6°`、镜头随 Camera 关键帧运动、`暂停` 高亮）
- [studio-host-scrub.png](studio-host-scrub.png)：点击时间尺 scrub 到 4.5s（角色变换 `X -442 Y 1702 1.42x -30°` 与镜头关键帧采样同步到视口与检查器）
- [studio-host-timeline-edit.png](studio-host-timeline-edit.png)：时间线剪辑编辑——主角变换片段右移、右边缘裁剪、关键帧拖动（被拖关键帧金色选中高亮，状态 `移动 1 个关键帧 (+0.36s)`）
- [studio-host-model-import.png](studio-host-model-import.png)：宿主搜索 `prism` → 点击导入静态模型 `prism_toy`（视口出现 `Actor #5 X-950 Y1600 1.29x`，检查器显示静态模型/8 套生成材质）
- [studio-host-timeline-zoom.png](studio-host-timeline-zoom.png)：Ctrl+滚轮以指针时间为锚缩放 2 档 → `时间线视图 1.21s – 6.59s（跨度 5.38s）`，刻度尺变细（2s..6s），片段/关键帧按视图裁剪
- [studio-host-timeline-pan.png](studio-host-timeline-pan.png)：滚轮平移视图 → `时间线视图 2.02s – 7.39s（跨度 5.38s）`，轨道内容随视图左移
- [studio-host-timeline-buttons.png](studio-host-timeline-buttons.png)：`+` 放大 ×2 + `>` 平移 → `时间线视图 3.12s – 7.51s（跨度 4.39s）`（工具栏 `- / + / 适应 / < / >` 按钮生效）
- [studio-host-timeline-split.png](studio-host-timeline-split.png)：在 2.4s 播放头处点 `分割` → 橙色变换片段拆成两段（`主角移动/弹跳` + `主角移动/弹跳 (2)`），分割点自动补边界关键帧、右段选中、角色采样 `X 335 Y 1729 1.58x +25°`
- [studio-host-timeline-keyframe.png](studio-host-timeline-keyframe.png)：在 3.5s 播放头处先在视口拖动主角（`X 2184 Y 674 1.47x +13°`）再点 `+关键帧` → 片段新增关键帧并提示 `已在 3.50s 记录关键帧`，新关键帧自动金色选中（第三行 `已选 1 关键帧`）
- [studio-host-timeline-keyframe-delete.png](studio-host-timeline-keyframe-delete.png)：点 `-关键帧` 删除选中关键帧 → 提示 `已删除 1 个关键帧`，片段恢复 5 个关键帧，角色回到时间线插值姿态 `X 178 Y 1647 1.47x +13°`
- [studio-host-timeline-keyframe-undo.png](studio-host-timeline-keyframe-undo.png)：点 `撤销` → 关键帧与姿态（`X 2184 Y 674 1.47x +13°`）一并恢复，提示 `时间线: 已撤销`
- [studio-host-timeline-multiselect.png](studio-host-timeline-multiselect.png)：空白轨道拖动框选 4 个关键帧（变换 3.0s/4.3s + 镜头 2.4s/4.8s）→ 4 键金色选中、第三行 `已选 4 关键帧`、状态 `框选: 已选 4 个关键帧`，播放头保持在 0
- [studio-host-timeline-snap-playhead.png](studio-host-timeline-snap-playhead.png)：播放头 3.5s 时拖动选中的 4 键整组 +0.5s → `移动 4 个关键帧 · 吸附 播放头`，绿色吸附线与 `吸附 · 播放头 3.50s` 胶囊，变换键 3.5s/4.8s、镜头键 2.9s/5.3s，角色 `X 620 Y 1600 1.50x +42°`
- [studio-host-timeline-snap-grid.png](studio-host-timeline-snap-grid.png)：把 1.7s 变换键拖到 2.5s 网格线 → `移动 1 个关键帧 · 吸附 网格` 与 `吸附 · 网格 2.50s` 胶囊（移动后角色采样 `X 0 Y 1600 1.50x -18°`，其它键未动）
- [studio-host-timeline-snap-keyframe.png](studio-host-timeline-snap-keyframe.png)：把 1.7s 变换键拖到镜头 2.4s 关键帧同一时间 → `吸附 · 关键帧 2.40s` 胶囊与绿色吸附线（下方镜头键对齐）
- [studio-host-timeline-snap-cursor.png](studio-host-timeline-snap-cursor.png)：右键菜单在 2.85s 设置游标标记（青色 `游标 2.85s` 胶囊 + 第三行 `清除游标 2.85s`）后把镜头 2.4s 键拖到游标 → `吸附 · 游标 2.85s`，镜头键金色停在游标线上
- [studio-host-timeline-cursor-chip.png](studio-host-timeline-cursor-chip.png)：右键菜单 `在 1.36s 设置游标标记` → 青色竖线 + `游标 1.36s` 胶囊，第二行 `更多` 之后临时出现 `清除游标 1.36s` 胶囊（无游标时该控件不占位）
- [studio-host-timeline-context-menu.png](studio-host-timeline-context-menu.png)：播放头停在 3.0s、右键 3.0s 关键帧打开不透明上下文菜单（`删除选中关键帧 (1)`、`全选关键帧 (10)`、`清空关键帧选择 (1)`、`分割剪辑`、`在播放头处加关键帧`、`复制剪辑`、`删除剪辑`、`在 3.00s 设置播放头`、`在 3.00s 设置游标标记`、`清除游标标记`），底层时间线文字被完整遮住
- [studio-host-timeline-batch-delete.png](studio-host-timeline-batch-delete.png)：框选 4 键整组移动到播放头吸附后点 `-关键帧` 批量删除 → `已删除 4 个关键帧`（变换 5→3 键、镜头 5→3 键），选择清空，角色回到剩余关键帧插值 `X 0 Y 1750 1.60x -5°`

- [studio-host-curve-linear.png](studio-host-curve-linear.png)：曲线编辑器默认直线模式——Y 频道 5 个关键帧以直线段连接，选中 1.7s 键显示 `直线` 芯片高亮、左侧频道读数与播放头读数，状态栏显示 `曲线 · Y=1880 t=1.70s`
- [studio-host-curve-bezier.png](studio-host-curve-bezier.png)：同一频道把 1.7s 键切到 `贝塞尔` 并拖出动手柄 → 蓝色入/出手柄 + 平滑拱起曲线，状态 `曲线手柄 · 出手柄 0.67s / +39.2`
- [studio-host-crossfade.png](studio-host-crossfade.png)：复制主角变换片段后副本落在 2.8–8.0s 与原件重叠，播放头 4.2s → 轨道显示交叉混合带与 `交叉混合 A 50% ⇄ B 50%`，角色采样 `X -192 Y 1785 1.54x -9°`
- [studio-host-crossfade-curve.png](studio-host-crossfade-curve.png)：双 clip 骨骼姿态混合 + 非线性交叉曲线（真实场景）——复制 `SentinelSway · 2` 后在 4.4–5.8s 与 `SentinelSway · 3` 重叠，播放头 5.1s；选中进入片段后第二行出现 `混合 平滑` 高亮芯片，骨架轨重叠胶囊显示 `姿态混合·平滑 A 50% ⇄ B 50%`，视口角色由引擎按 A/B 双调色板 50/50 混合姿态，状态 `交叉混合曲线: 平滑`
- [studio-host-edit-ripple.png](studio-host-edit-ripple.png)：波纹剪辑（真实场景）——`波纹` 高亮，拖动 `SentinelSway · 1` 右边缘（把手青色）从 1.8s 缩到 1.0s，后续 `SentinelSway · 2 / 3` 同步左移 0.8s（起点 1.4s / 3.6s），状态 `波纹剪辑 · 结束 1.00s (-0.80s)`
- [studio-host-edit-roll.png](studio-host-edit-roll.png)：滚动剪辑（真实场景）——把 `SentinelSway · 2` 移到 1.0s 与 `SentinelSway · 1` 相接后，`滚动` 高亮并拖动接缝（青色竖线 + 白色菱形手柄）到 1.3s：左段 0–1.3s、右段 1.3–2.8s 且显示 `源 +0.30s` 徽标 + 波形相位偏移，状态 `滚动剪辑 · 接缝 1.30s (+0.30s)`
- [studio-host-edit-slip.png](studio-host-edit-slip.png)：滑移剪辑（真实场景）——`滑移` 高亮，拖动 `SentinelSway · 2` 主体右移 0.5s，片段起止/时长不变而源偏移环绕到 1.8s（`源 +1.80s` 徽标、波形相位变化），状态 `滑移剪辑 · 源偏移 1.80s (+0.50s)`
- [studio-host-adaptive-1024x700.png](studio-host-adaptive-1024x700.png)：1024×700 窗口自适应（真实场景重拍）——双轴缩放布局，两行时间线与视口胶囊保持完整，角色卡提示缩短为 `在底部动画组时间线编辑`，标题/状态不重叠，行内提示不越界（1440×900 由 `layouts_fit_narrow_short_and_large_windows` 单测覆盖）
- [studio-host-adaptive-900x760.png](studio-host-adaptive-900x760.png)：900×760 窄高窗口（真实场景重拍）——侧栏/检查器按宽度收缩，中央视口与时间线保持完整，角色卡按钮与 `一步操作` 帮助框全部收在玻璃圆角内
- [studio-host-adaptive-720x520.png](studio-host-adaptive-720x520.png)：720×520 小窗口（真实场景重拍）——两行时间线胶囊完整显示，视口选中标签 `ACTOR #1 X0 Y1600 1.5X -18DEG` 自动让开工具栏/统计/坐标轴面板（不压住任何玻璃胶囊），底部提示退化为短句 `拖拽移动`，角色卡底部按钮完整收在圆角面板内
- [studio-host-adaptive-720x520-curve.png](studio-host-adaptive-720x520-curve.png)：720×520 曲线编辑器（真实场景）——点击 `曲线` 后频道条/插值条与折线图在最小窗口内完整显示，曲线点、网格与左侧读数不越界
- [game-ui-800x600.png](game-ui-800x600.png)：游戏窗口 800×600——顶部/底部真实 Liquid Glass 卡片（squircle 圆角、边缘高光与折射）、发光进度条，标题/分数/状态行/提示全部在界内
- [game-ui-1024x768.png](game-ui-1024x768.png)：游戏窗口 1024×768——同一套 Liquid Glass HUD 自适应放大，玻璃卡片、进度条与场景状态/底部提示对齐
- [game-ui-640x480.png](game-ui-640x480.png)：游戏窗口 640×480——标题/状态行/底部操作提示自动缩放，无文字裁切或越界
- [game-ui-pause-1024x768.png](game-ui-pause-1024x768.png)：游戏暂停菜单 1024×768——独立圆角玻璃暂停大卡（不再叠加平铺矩形面板，毛玻璃后可见模糊的 3D 场景）+ 半透明深蓝/青色主题，HUD 文本全部隐藏，模式行截断显示，`CALLSIGN (IME)`、带边框的内嵌滚动手册与按钮完整收在卡片圆角安全区内，底部留白、无切字
- [game-ui-pause-640x480.png](game-ui-pause-640x480.png)：游戏暂停菜单 640×480——可用高度不足时隐藏手册只保留控件，模式行截断但可读，按钮与 `CALLSIGN (IME)` 输入框完整收在圆角玻璃卡片内

## 已验证

- 120 帧默认验收（通用场景切片模式）：`submitted=120 failures=0 final_size=1024x768 resize_seen=true mode=scene scene_entities=20`；日志记录 `cooked manifest library loaded: generation=1 textures=3 models=1 materials=10 refs=42` 与 `runtime autosave saved: slot=autosave generation=1`。
- 120 帧旧 World 模式验收（`TRIT_WINDOW_MODE=world`）：`submitted=120 failures=0 resize_seen=true mode=world scene_entities=0`，旧 `assets/levels/demo.trit` + `World` 路径仍可直接运行。
- 实机快捷键验收（`D:/tmp` 隔离数据目录）：F6 录制 326 步 → F6 停止 → F7 校验 `frames=326 clean=true`；F5 `slot=quick generation=1 score=1/8` → F9 读回同一 tick/score；F10 `cooked assets: entries=5 reused=5` + `cooked hot reload applied: generation=2 changes=0 missing_refs=0`；空闲窗口聚焦链接触发按键时也可正常退出并清理。
- 900 帧自动实玩（`play-demo.ps1`，默认场景模式）：按住 W 4.7 秒实际收集 **2/8** 晶体，切片实体数 `20 -> 18`、引用数 `42 -> 36`、可收集数 `8 -> 6`，HUD、计时、音频 voice 与自动存档同步更新；暂停/恢复与截图抓取稳定通过。
- 截图（已由切片 demo 刷新）：
  - [window-game-start.png](window-game-start.png)：PBR 纹理地板、GPU 蒙皮晶体、方向光阴影、45° 旋转的父子雕塑、巡逻哨兵区域和 `GENERIC SCENE  TICK …  ENT 20  REFS 42  AUDIO 3v  ASSETS #1` HUD
  - [window-game-collected.png](window-game-collected.png)：切片收集 2/8 后实体/引用数下降（`ENT 18  REFS 36`）
  - [window-game-paused.png](window-game-paused.png)：暂停菜单显示 `MODE: GENERIC SCENE | TICK … ENT 18 REFS 36 AUDIO 3v ASSETS #1`、`SAVE (F5)`/`LOAD (F9)` 按钮与 `SWITCH TO WORLD DEMO`
- 联机验收（`D:/tmp` 隔离数据目录）：
  - Host 单窗口 180 帧：`net host listening tls=127.0.0.1:7700 udp=127.0.0.1:<port>`、`net client status=JOINED client=Some(1) tick=10 detail=online` → `tick=15 detail=online+udp`；`VALIDATION frames=180 submitted=180 failures=0 ... scene_entities=37`，退出时 `net host shutdown: ticks=190 joins=1 inputs=6 snapshots=195`。
  - 双窗口实机（host 900 帧 + client `alice` 480 帧，客户端按住 W 2.6 秒）：host `joins=2 inputs=142 snapshots=1438 ticks=923`、client `JOINED client=Some(2) tick=175 detail=online+udp`，双方共享权威比分 `score=1/8`（客户端移动收集晶体 1）；client `VALIDATION frames=480 submitted=480 failures=0 scene_entities=36`；host 在客户端断开且租约过期后回收其槽位得到 `scene_entities=35`、`frames=900 failures=0`。
- `scripts/check.ps1` 全门禁通过（fmt + clippy + 197 项测试 + 120 帧窗口验收；v1.2 重跑：`VALIDATION frames=120 submitted=120 failures=0 ... final_size=1024x768 final_hash=db52ee687584f30b score=0/8 time=58 state=Playing pointer_events=0 resize_seen=true mode=scene scene_entities=20`）；`scripts/perf-budget.ps1` 120/300 帧平均 18.66 / 17.58 ms（早前测量），在 25 ms/帧预算内。
- LSSMJ `lssmj-glass` 20 项（材质 10 + 动效 10）、`lssmj-scene-wgpu` **71** 项 CPU 测试（16 个 GPU 离屏 smoke 按需 `--ignored` 运行）、`lssmj-assets` 142 项、`lssmj-ui` 117 项、`lssmj-surface` 2 项、`lssmj-view-cpu` 4 项通过；引擎 `trit-view-adapter::shape_hint` 9 项通过（含模型缩放提示位）。
- app 测试共 197 项：lib 95 项（含 `asset_editor` 7、`studio` 11、`exhibit` 7、`editor_protocol` 3、`animation_sequence` 16、`editor_host` 18、`video_lib` 2、`device_audio` 2：设备线程混音/单声道折叠/多声道静音/暂停恢复，切片系统/存档回放/音频/cooked 工程/旧 `SceneDemo` 与资产校验）、bin 20 项（诊断/崩溃恢复 13 + 恢复不变量 1 + `game_from_slice` 映射 1 + 游戏 HUD 面板/暂停卡布局 2 + `trit-studio-viewport` HUD 可读性与边界 1 + `trit-gui` MCP 初始化/工具列表与 24 工具往返 2）、集成测试 `slice_assets` 2 项、`multiplayer` 5 项、`media_cli` 2 项、`trit-cook-lssmj` 73 项；格式与 Clippy 通过。引擎侧 `lssmj-scene-wgpu` 71 项 CPU 测试通过，GPU 蒙皮 smoke 本机通过；app 侧新增 `trit-physics` 13 项 + doctest、`trit-audio-device` 3 项 + doctest（另有 1 项真实 WASAPI 端点 `--ignored` 本机通过）、`trit-anim` 新增 `ik_solver` 6 项，`trit-runtime` `layers` 2 项通过。

## Liquid Glass UI 重做（v1.4，2026-12-20）

- **问题定位**：外层面板此前已经走 `glass.wgsl`，但内层按钮/滑块/标签/片段/展台预览仍由 `lssmj-ui::UiCanvas` 的轴对齐 `rect`/`outline` 绘制（顶点只有位置 + 颜色），看起来是贴了一层玻璃的平面线框；同时主机背后是纯黑清屏，玻璃没有可折射的内容，且 `glass.wgsl` 用 SDF 有限差分求法线再叠加 `pow(x, 2.0)` 与反向 `smoothstep`，在 squircle 内部产生 NaN/折痕三角形。颜色又按显示值写入线性管线，导致面板发灰发亮、选中态偏粉。
- **真实图元（LSSMJ `lssmj-ui`，既有 `bfxh/LSSMJ` 仓，不新建独立仓）**：`UiCanvas` 新增 CPU 三角化并抗锯齿的 `rounded_rect` / `rounded_rect_gradient` / `rounded_rect_quad` / `rounded_outline` / `rounded_outline_gradient` / `circle` / `circle_gradient` / `rounded_shadow` / `triangle`，逐三角形套用 clip 栈（Sutherland–Hodgman）与 1px alpha 羽化；新增 5 项图元单测（`lssmj-ui` 117 项全通过）。50-app 的 `studio_ui` 统一改用胶囊玻璃控件（渐变体 + 顶部高光 + 渐变描边 + 选中外发光）、玻璃卡片、内凹槽、胶囊滑轨与圆旋钮、iOS 风格开关、圆角高光调色板。
- **真实液态玻璃（LSSMJ `lssmj-scene-wgpu`）**：新增 `SceneWgpuBackend::set_backdrop_images`（在 3D 场景合成后、模糊金字塔前把位图写入 `Rgba8UnormSrgb` 背板，带摘要缓存与 resize 重建；帧哈希参与）；主机生成深海军蓝极光背板（半分辨率，青/紫/靛/琥珀色团 + 极光带 + 抖动），面板因此真正产生模糊、折射、色散与边缘聚光。`glass.wgsl` 改用解析圆角盒法线 `glass_normal`（彻底消除 NaN/折痕）、修正反向 smoothstep 边缘并移除 `pow(负数, 2.0)`，保留斜向扫光/底部焦散/上缘反射并强化方向性镜面描边。
- **编辑器视觉**：移除面板内层直角黑罩与重复 1px 方框，改为圆角内层暗化渐变 + 顶部光谱细高光；顶栏换成发光标志 + 分段胶囊（编辑/展台/展馆）+ 胶囊搜索栏（自绘放大镜/清空胶囊）+ 低动效开关；侧栏行改为圆角选中卡片与带高光的矢量图标，底部渐隐并跳过半截行；检查器滑块/调色板/动作按钮全部圆角玻璃化；时间线轨道/片段改圆角渐变胶囊、菱形关键帧、胶囊播放头、圆角右键菜单与玻璃胶片条，曲线编辑器改内凹图床、菱形键点与圆形手柄；嵌入视口用 Win32 `SetWindowRgn` 圆角裁切。
- **自适应（720×520 / 900×760 / 1024×700 / 1280×800）**：`host_layout` 在紧凑窗口保持顶栏/时间线最小像素高度，`timeline_geometry` 修复轨道高度被错误 clamp 导致最后一行越出圆角面板的问题（新增 `timeline_tracks_and_top_bar_modes_fit_compact_windows` 单测）；窄窗隐藏品牌副标题并左移模式胶囊，字体最小 9px，侧栏/展馆/时间线使用省略号截断，角色卡在高度 <360px 时隐藏次要骨骼段落，展馆材质页在窄舞台切为全宽样例卡，720×520 展馆/编辑器所有控件保持在面板圆角内。
- **验证**：`lssmj-ui` 117 项（14 lib 含 5 新图元 + 24 extensions + 12 font_input + 31 text_editing + 21/15）、`lssmj-scene-wgpu` 71 项 CPU + `gpu_offscreen_smoke_glass --ignored` 本机通过；两 crate `clippy --all-targets -D warnings` 通过；LSSMJ PR #60 合并到 `main`（`598da41`），引擎对齐 pin `273bbb1`；app 全工作区 **197** 项测试、`scripts/check.ps1` 全门禁通过（fmt + clippy + test + 120 帧窗口验收，游戏 `final_hash=db52ee687584f30b`），宿主 120 帧 `submitted=120 failures=0`（`final_hash` 随 PID/时序变化，例如 `2014dd21fe414a07` / `b0c9a9e6098ef1c7`）；游戏 120 帧 `final_hash=db52ee687584f30b`。主要截图已重拍：`studio-host-editor.png`、`studio-host-exhibit-*.png`、`studio-host-adaptive-*.png`、`studio-host-video-timeline.png`、`studio-host-audio-track.png`、`studio-host-edit-*.png`、`studio-host-curve-*.png`、`studio-host-crossfade-curve.png`、`studio-host-ripple-delete-menu.png` 等。

## 引擎补全接入（v1.1，2026-12-20）

### 真实音频设备输出（游戏窗口）
- [device_audio.rs](trit-window/src/device_audio.rs) 的 `DeviceAudio` 在 `App::new` 打开默认音频输出（`trit-audio-device::DeviceStream`），独立音频线程内维护 `trit_audio::Mixer`：
  - `slice_audio::device_clips()` 合成 5 个 clip（`sentinel_hum`、`collect`、`pulse`、`win`、`lose`），按设备采样率/声道数重采样与折叠；
  - 场景/联机模式随 `playing` 播放循环环境音，暂停即时静音（`set_active(false)`）；World 模式关闭 loop（`set_loop(false)`）；
  - 事件镜像：`EVENT_COLLECT` → `trigger_collect`、`EVENT_AUDIO_PULSE` → `trigger_pulse`、`EVENT_GAME_WON/LOST` → `trigger_win/lose`（本地与联机快照事件两条路径都接入）；
  - 无端点/初始化失败时记录 `audio output device unavailable: ...` 并回退到原有纯 PCM `SliceAudio` 统计，不阻塞游戏；
  - 实测日志 `audio output device opened: 48000 Hz 2 ch F32 32-bit buffer=9600 frames`，800×600 游戏窗口 101 帧正常退出（[game-ui-device-audio.png](game-ui-device-audio.png) 为接入真实音频输出后的抓图，游戏画面/玻璃 HUD 无回归）；`device_audio` 2 项单测覆盖设备混音、单声道折叠、多声道补零与暂停恢复。
- 设备层细节见 [30-engine README](../30-engine/code/README.md) v1.1 与 `crates/trit-audio-device`（WASAPI 共享模式事件驱动、f32/PCM16/PCM32、`WavSink`、`StreamResampler`）。

### AI bridge：`trit-gui`（MCP stdio + 单次 CLI）
```powershell
cargo run -p trit-window --bin trit-gui -- mcp --root <project-root>
cargo run -p trit-window --bin trit-gui -- call timeline.state --root <project-root>
```
- MCP JSON-RPC 2.0 over stdio：`initialize` / `notifications/initialized` / `ping` / `tools/list` / `tools/call`（未知方法 -32601、解析错误 -32700）；**24 个时间线工具**：`timeline.state/sample/load/save/reset_default/set_playhead/select_clip/add_transform_key/add_camera_key/set_key_interp/set_fade_curve/move_clip/trim_clip/ripple_trim/roll_cut/slip_clip/split_at_playhead/duplicate_clip/delete_clip` + v1.2 新增 `timeline.ripple_delete_clip/slide_clip/add_audio_clip/add_video_clip/apply_curve_template`，`ripple_trim` 支持 `all_tracks`，`interp` 支持 `auto_clamped`，`sample.skeleton_blend` 附带 `pose_count` 与 `poses` 数组；JSON 参数严格校验，错误以 `isError: true` 返回；
- 直接复用 `trit_window::animation_sequence::AnimationSequence`，默认读写 `<root>/assets/animations/studio_sequence.motion.json`，保存采用临时文件 + rename 原子替换；
- 单测 `mcp_initialize_list_and_timeline_tools_roundtrip` 与 `mcp_new_timeline_tools_cover_audio_templates_ripple_delete_slide_and_auto_clamp` 覆盖初始化、工具列表、关键帧/插值/曲线模板、波纹（含全轨）/滚动/滑移/滑动/波纹删除、音频剪辑、复制并设置 `smooth` 交叉曲线、采样出姿态数组与双 clip 混合、保存/读取往返与错误参数。

### 引擎核心新增（30-engine v1.1）
- `trit-physics`：确定性 3D 刚体求解器 —— 球/有向盒/胶囊、SAT 15 轴 + 参考面裁剪（≤4 接触点）/边-边接触、顺序冲量 + 库仑摩擦 + 阈值恢复 + 阻尼、精确四元数积分、分裂冲量位置修正；`cargo run -p trit-physics --example physics_demo --offline` 输出 6 体落地结果；不替换旧 `trit-world`。
- `trit-audio-device`：真实 WASAPI 输出（零第三方依赖，原始 COM FFI），含 `WavSink` 离线 WAV 输出与 `StreamResampler`；`cargo test -p trit-audio-device -- --ignored` 在带端点机器上通过。
- `trit-anim`：FABRIK IK 求解器（`solve_ik_chain` / `solve_ik_chain_scene`，精确骨长、极向量旋转弯曲平面、权重混合、不可达拉伸），`tests/ik_solver.rs` 6 项通过。
- 层约束：`trit-runtime` `layers` 测试已把 `trit-physics`、`trit-audio-device`、`trit-media` 纳入 `ALLOWED` 并通过（2 项）；引擎全工作区 `cargo test --workspace --offline -j 1` 通过（EXIT=0，289 个测试套件共 2372 项通过）。

## 时间线/展馆补全（v1.2，2026-12-20）

> 本轮补齐了上一版边界中列出的剩余跨轨波纹、波纹删除、滑动（Slide）、超过两段的姿态混合、自动钳制切线、曲线模板、音频波形轨道与展览模块（图标馆 / 组件状态矩阵 / 音频展品 + 展馆模式）；**视频仍然不做**。

### 时间线：跨轨波纹 / 波纹删除 / 滑动
- **跨轨波纹**：`AnimationSequence::ripple_trim_clip_all_tracks(clip_id, new_end_s)` 在单轨波纹基础上把其它轨道中起点不早于被编辑片段旧结束点的片段一起平移；增长受时间线末尾与 follower 末端夹取，缩短受最小 0.2s 与 follower 起点夹取。UI：选中 `波纹` 工具后 **Shift + 拖动片段右边缘** 进入全轨联动，状态 `波纹剪辑 · 全轨 结束 x.xxs (±d.dds)`；普通拖动仍是单轨波纹并提示 `（Shift 联动全轨）`。
- **波纹删除**：`ripple_delete_clip(clip_id)` 删除片段并把同轨后续片段与其它轨道中起点不早于被删片段结束点的片段整体左移被删时长（下限 0）。UI：时间线右键菜单新增 `波纹删除剪辑`（带撤销快照），状态 `波纹删除 <名称> · 后续剪辑前移 x.xxs`。
- **滑动（Slide）**：`slide_clip(clip_id, delta_s)` 要求前后相邻片段都紧贴（间隙 ≤ 0.02s），左邻时长 +delta、当前片段起点 +delta、右邻起点 +delta 且时长 −delta；右邻若为 skeleton/audio 则 `source_in_s += delta mod source_duration` 保持时间线内容锚定，transform/camera 以新入点重定基并补边界键；夹取由左邻来源上限 / 时间线、右邻最短 0.2s 与来源上限共同决定。UI：第二行新增第 4 个互斥工具 **滑动**（40s 宽按钮组仍保证 720 宽窗口不溢出），拖动片段主体执行，状态 `滑动剪辑 · 起点 x.xxs (±d.dds)`；无紧贴邻居或已到边界时给出对应提示。
- 右键菜单高度压缩为 16s 项 / 4s 分隔（13 项在 1280×800 时间线内完整显示不溢出），`layouts_fit_narrow_short_and_large_windows` 同步按四工具宽度断言。

### 时间线：4 段骨骼姿态混合（GPU）
- 宿主 `SampledSkeletonBlend` 新增 `poses: [SampledSkeletonPose; 4]` 与 `pose_count`（主导权重优先、近等权重保持较早片段在前；超过 4 段截断为前 4 段并重新归一化；旧 `clip_a/clip_b/time_a_s/time_b_s/weight_b` 字段继续作为前两段摘要；`active_poses()` 返回有效切片）；`sample.skeleton` 加权时钟按保留的姿态重新归一化。
- 协议 `ViewportAnimBlend` 新增可选 `times_s`/`weights`（`serde(default)`；2 段及旧消息省略字段保持兼容，`pose_slots()` 回退到 A/B 并补齐 4 槽）；`StudioState::set_animation_blend_poses` 与 `AnimClockBlend.times_s/weights/pose_count` 存储多姿态状态。
- 渲染器（LSSMJ `lssmj-scene-wgpu`）：新增 `PoseMix { entity_id, times_s: [f32;4], weights: [f32;4] }` 与 `SceneWgpuBackend::set_pose_mixes`（旧 `PoseBlend/set_pose_blends` 保留并转换为 4 槽）；`ModelInstance`/`GpuModelInstance` 扩展为 **80 字节**（`pose_times/pose_weights`，GPU 顶点属性 location 10 `Uint32x4` + location 11 `Float32x4`）；调色板缓冲为 `MAX_SKIN_POSE_GROUPS(8) × 4 × joint_count`，`prepare` 按四时钟 key 去重上传（重复时钟复用上一槽 palette）；主通道与 CSM 阴影的 `skin_main_vertices/skin_shadow_position` 按权重累加最多 4 个 LBS 矩阵并归一化；`sanitize_pose_mix` 负责非有限时钟/权重清洗、去零、压缩与归一化。GPU 离屏 smoke `gpu_offscreen_smoke_skinned_model_matches_cpu_lbs` 本机（RTX 4060 Ti）通过，验证新着色器/管线编译与单姿态结果和 CPU LBS 逐像素一致；宿主骨架轨 3 段以上重叠时胶囊显示 `姿态混合·<曲线> N 段姿态`。
- 展馆模式下视口子窗口通过 `viewport_embed::set_child_visible` 隐藏/恢复，退出展馆自动重新显示；视口进程保持运行并继续接收 `Sync`。

### 时间线：自动钳制切线 / 曲线模板 / 音频波形轨道
- `KeyInterp::AutoClamped`：Fritsch–Carlson 单调三次 Hermite 采样（端点与局部极值斜率为 0，其余按加权调和平均），首/尾键与极值处切线自动放平，保证相邻键之间无过冲；曲线编辑器新增 `钳制` 插值芯片，选中 AutoClamped 关键帧时绘制**琥珀色派生切线手柄**（不可拖拽），曲线左列说明改为 `钳制无过冲 · 模板套用`。
- `CurveTemplate { Linear, Smooth, EaseOut, Bounce, Stepped, AutoClamped }` 与 `AnimationSequence::apply_curve_template`：对有选中键的频道按所选键应用，未选键时应用到全部关键帧；`EaseOut`/`Bounce` 写入每段贝塞尔手柄（Bounce 出手柄过冲 2×dv、入手柄 0.5×dv，EaseOut 出手柄 0.85×dv、入手柄 0），其余模板清空手柄；曲线顶栏新增 `模板 <名称>` 芯片循环切换并高亮，应用时记一步撤销，状态 `曲线模板: <名称> · 已应用 N 个关键帧（全部）`。
- `TrackKind::Audio` + `ClipKind::Audio { clip_name, source_duration_s, source_in_s }`：严格 JSON 校验（轨道/片段类型匹配、名称长度、时长 >0、`0 ≤ source_in_s < source_duration_s`），支持 `sample()` 忽略音频轨、滑移/滚动/分割续接（右半 `source_in = (source_in + local) mod source_duration`）、裁剪与波纹联动、`ripple_delete_clip`、`slide_clip` 源偏移回绕。
- `AnimationSequence::add_audio_clip(clip_name, source_duration_s, start_s)`：首次使用创建 `音频波形 · Audio` 轨；起点 0.05s 吸附并夹取到时长上限。第三行工具栏新增 `+音频` 按钮（id 0x935），每次点击按当前音频片段数循环添加 `sentinel_hum`(1.0s) → `win`(1.5s) → `collect`(0.30s) → `pulse`(0.10s) → `lose`(1.5s) 并记撤销；`slice_audio::waveform_peaks(clip_name)` 用 `OnceLock` 缓存 160 段归一化峰值包络并绘制真实波形轨道（选中/滑移相位随 `source_in_s` 变化并显示 `源 +x.xxs` 徽标），轨道头 4 轨时只显示标题避免小行高重叠。
- `trit-animation 1` 文档保持旧文件兼容（新增字段均带默认/忽略线性），`from_json` 继续拒绝轨道类型不匹配与越界源偏移。

### 展馆（Exhibit）模式与展览模块
- `EditorMode::Exhibit`（顶栏第三按钮 `展馆`，id 0x12；`search_box_rect` 按 3 个模式按钮重算）让宿主在 2D 展馆模式与 3D 编辑/展台间切换；展馆模式忽略 3D 舞台指针/镜头交互，宿主隐藏嵌入视口并以三栏绘制：左栏 `展馆 Exhibits` 分类（10 个分类 2 列 5 行，46 件展品计数，v1.3 增视频馆）+ 可滚动展品列表（图标/材质/组件/动效/图片/音频/3D 缩略图、收藏星标、滚轮滚动、与全局搜索框联动）+ 右侧详情/收藏/主操作按钮/参数控件 + 中间舞台预览；`paint_hall_stage` 同时接入独立 `StudioState::paint` 与宿主 `paint_exhibit_frame`。
- **图标馆**：`IconId` 12 个自有矢量图标（Crystal/Shield/Bolt/Star/Heart/Lock/Search/Play/Pause/Sliders/Volume/Layers），`IconShape::{Line,Circle,Rect,Poly}` 在 24×24 网格定义并由 `draw_icon_shapes` 以像素尺寸抗锯齿式描边/扫描线填充绘制；Icon Lab 参数 `IconLab { size, stroke_px, filled }` 可通过右侧步进器/开关或舞台底部 5 块玻璃砖（24/32/48/64/96px）实时切换，舞台大玻璃砖显示光学居中十字参考线。`IconLab` 默认 48px / 线宽 1.8 / 描边（可切填充）。
- **组件馆**：`ComponentId` 8 类（Button/Toggle/Slider/Input/Segmented/Card/Progress/Toast），`ComponentState` 8 状态（默认/悬停/按下/聚焦/禁用/加载/错误/选中）；舞台按宽度自适应 4×2 或 2×4 矩阵，每个格子用 `paint_hall_component_widget` 画出对应组件在该状态下的玻璃控件（外发光、按压位移、聚焦环、禁用降透明、加载旋转条/进度滑动、错误红描边、选中强调条等），点击格子或右侧状态芯片切换高亮并在底部/右侧显示状态说明。
- **音频馆**：`AudioClipId` 5 个合成音频（`sentinel_hum`/`collect`/`pulse`/`win`/`lose`）引用 `slice_audio` 真实峰值包络；舞台显示波形（已播放部分强调色 + 播放头）、峰值条、L/R 声像电平条与可摆动的空间声像轨/居中指示；右侧提供播放/停止、循环开关、空间开关、触发次数/进度/峰值读数；`ExhibitState::advance` 推进 0.25–4x 可循环的试听进度并在单次结束或低动效模式下停止，选中不同展品自动重置试听状态。
- **其余展品**：材质馆显示预设调色板样本卡与 8 项参数（模糊半径/圆角/折射厚度/IOR/描边宽度与强度/着色强度/不透明度），主按钮 `apply_glass_preset` 将预设应用到编辑器样式；动效馆绘制 72 采样曲线、玻璃卡跟随数值移动并支持重播/循环/0.5x/1.0x/2.0x；图片展品推送素材缩略图并保持宽高比；3D 展台绘制旋转发光体构图并可通过主按钮在 3 个展台间切换；`ExhibitState::sync` 在素材库刷新时保留筛选/收藏/选中。
- 截图（全部为 1280×800 真实宿主/视口进程抓图，除 720×520 自适应图外）：
  - [studio-host-edit-slide.png](studio-host-edit-slide.png)：滑动工具（`滑动` 高亮）先拖动 `SentinelSway · 2/3` 紧贴成链，再拖动中间片段右移 0.3s，夹取后应用 +0.20s（左邻 2.0s、中间起点 2.00s、右邻起点 3.80s / 时长 1.6s 并出现 `源 +0.20s` 徽标），状态 `滑动剪辑 · 起点 2.00s (+0.20s)`
  - [studio-host-edit-ripple-all.png](studio-host-edit-ripple-all.png)：`波纹` 高亮 + Shift 拖动 `SentinelSway · 1` 右边缘 +0.2s，同轨 `SentinelSway · 2/3` 与另一轨已移至 1.8s 的变换片段同步右移到 2.0s（跨轨联动），状态 `波纹剪辑 · 全轨 结束 2.00s (+0.20s)`
  - [studio-host-ripple-delete-menu.png](studio-host-ripple-delete-menu.png)：右键 `SentinelSway · 1` 打开不透明上下文菜单，`波纹删除剪辑` 项悬停高亮（菜单完整落在时间线面板内）
  - [studio-host-curve-clamped.png](studio-host-curve-clamped.png)：曲线编辑器 `缩放` 频道，顶栏 `钳制` 插值芯片与 `模板 钳制` 芯片同时高亮，整条曲线为无过冲自动钳制三次曲线，选中 1.7s 键显示金色高亮与琥珀色派生水平切线手柄，状态 `曲线 · 缩放 = 1.68 t=1.70s`
  - [studio-host-audio-track.png](studio-host-audio-track.png)：连续点 `+音频` 并移动播放头添加 5 个音频剪辑（hum/win/collect/pulse/lose），第四轨 `音频波形 · Audio` 绘制真实峰值波形、`源` 徽标与选中轮廓，状态 `已添加音频剪辑 lose @ 3.80s`
  - [studio-host-exhibit-icon.png](studio-host-exhibit-icon.png)：展馆 · 图标馆（左侧 9 分类与 12 个自有图标列表 + 收藏星标、中间 48px 盾牌图标大玻璃砖 + 光学居中十字与 24/32/48/64/96px 玻璃砖、右侧详情与 Icon Lab 尺寸/线宽/填充/重置控件）
  - [studio-host-exhibit-component.png](studio-host-exhibit-component.png)：展馆 · 组件馆（按钮组件 4×2 状态矩阵，`按下` 格子高亮；每格绘出该状态下按钮的确认操作胶囊/按压位移/禁用降透明/错误红描边/选中强调色等，右侧 8 状态芯片与说明）
  - [studio-host-exhibit-audio.png](studio-host-exhibit-audio.png)：展馆 · 音频馆（`sentinel_hum` 正在循环试听：满幅波形 + 播放头约 79%、峰值条、L/R 声像电平与空间声像滑块、右侧 `停止音频`/循环开/空间开/触发 1 次/进度 79%/峰值 1.00）
  - [studio-host-exhibit-audio-waveform.png](studio-host-exhibit-audio-waveform.png)：展馆 · 音频馆 `collect` 下扫短音（0.30s）真实衰减波形包络与单次完成态（进度 100%）
  - [studio-host-exhibit-material.png](studio-host-exhibit-material.png) / [studio-host-exhibit-motion.png](studio-host-exhibit-motion.png)：展馆 · 材质馆（清透玻璃样本卡 + 8 项参数）与动效馆（标准过渡缓动曲线图 + 跟随数值移动的玻璃卡）
  - [studio-host-exhibit-720x520.png](studio-host-exhibit-720x520.png)：展馆在 720×520 窄窗口下的自适应（分类两列、列表滚动、大玻璃砖与右侧 Icon Lab 控件均无越界）
  - [studio-host-editor.png](studio-host-editor.png)：刷新默认编辑工作区截图（第二行含 `曲线/波纹/滚动/滑移/滑动`，第三行含 `+音频`，三行工具栏与时间线无重叠）
- 测试：app 全工作区 **197** 项通过（`trit-window` lib **95**：`animation_sequence` 16 含自动钳制/模板/音频/跨轨波纹/波纹删除/滑动/4 姿态混合，`editor_host` 18 含紧凑窗口轨道/顶栏布局与滑动/全轨波纹/波纹删除菜单/音频按钮/模板芯片/展馆模式界面点击/视频按钮导入与时间线胶片，`exhibit` 7 含图标/组件/音频/视频展品，`editor_protocol` 3 含多姿态槽位往返，`studio` 11、`video_lib` 2、`device_audio` 2 等；`trit-gui` 2 含 24 工具与新工具往返；`main` 17、`trit-studio-viewport` 1、`trit-cook-lssmj` 73、集成测试 9）；`lssmj-scene-wgpu` **71** 项 CPU 测试通过（16 GPU smoke 按需，本机实跑 `gpu_offscreen_smoke_skinned_model_matches_cpu_lbs` 通过）。`scripts/check.ps1` 全门禁通过（fmt + clippy -D warnings + test + 120 帧窗口验收 `final_hash=db52ee687584f30b`）。

## 视频导入、解码与时间线（v1.3，2026-12-20）

> 本轮补齐视频导入、解码与时间线（GIF / APNG / MJPEG·RGB AVI / Y4M）；H.264/HEVC/AV1/VP9、MP4/MKV/WebM、音视频同步与硬件解码仍不做。

### 引擎：`trit-video`（30-engine）
- 新增 `30-engine/code/crates/trit-video`：无头、与渲染无关，`DecodedVideo::decode(&[u8])` / `decode_file(&Path)` 按魔数识别容器，输出有界 RGBA8 帧序列 + 逐帧时长 + 累计起点 + 缩略图：
  - **GIF**（`gif 0.14` 非默认 feature + `weezl`）：RGBA 透明合成、Disposal `Any/Keep/Background/Previous`、10ms 帧延迟、`NETSCAPE2.0/ANIMEXTS1.0` 循环判定；
  - **APNG**（`png 0.18`）：`acTL`/`fcTL` 子帧矩形与偏移，自实现 `DisposeOp::{None,Background,Previous}` 与 `BlendOp::{Source,Over}` Alpha 合成、`num_plays` 循环判定、默认 IDAT 非动画帧跳过；静态 PNG 明确返回 `Unsupported`；
  - **AVI**：自研 RIFF 解析（`hdrl/avih`、`strl/strh+strf`、`movi` 的 `##dc/##db` 与 `LIST rec` 递归）；MJPEG（`MJPG/JPEG/dmb1/AVDJ`，`jpeg-decoder 0.3.2 default-features=false` 零依赖）与未压缩 RGB24/RGB32（bottom-up/top-down，24-bit 4 字节行对齐）；
  - **Y4M**：`W/H/F/C` 头，`C420/C420jpeg/C420mpeg2/C420paldv/C422/C444/Cmono`，BT.601 limited-range 转 RGBA。
- 资源上限：输入 64MiB、单边 1920px、480 帧、单帧 16MiB、总解码 192MiB，超限 `VideoError::TooLarge`；`frame_index_at/frame_at/sample_rgba` 确定性二分采样并夹取首尾，`thumbnail_fit`（保比例）与 `thumbnail_fill`（居中裁剪）输出 `VideoThumb`。
- 测试：`trit-video` 3 项单测 + 6 项集成测试（随仓固定样本 `tests/fixtures/{orbit.gif,pulse_grid.apng,sentinel_scan.avi,demo.y4m}`），clippy `-D warnings` 通过；`trit-runtime --test layers` 的 `ALLOWED` 补入 `("trit-video", &[])`；引擎全工作区 `cargo test --workspace --offline -j 1` **292 个测试套件 2381 项通过**（v1.1 为 289/2372）。

### 50-app：素材库、时间线、展馆与 AI bridge
- **视频库**（`trit-window/src/video_lib.rs`）：启动时扫描 `<assets>/videos`（`.avi/.gif/.apng/.y4m`，按文件名排序并记录损坏文件错误），`import_file/import_bytes` 解码入馆并分配稳定 id，`ensure_demo` 在无素材时生成内置程序化 Y4M 演示片段（192×108、24 帧 12fps、2.0s）；每素材按 `(frame,w,h,fill)` 缓存 fit/fill 缩略图；`timeline_frame_index(source_in, local, source_duration)` 按源周期回绕映射到真实帧号。
- **随仓视频素材**：`assets/videos/orbit.gif`（320×180 环绕粒子）、`pulse_grid.apng`（320×180 哨兵扫描 APNG）、`sentinel_scan.avi`（320×180 24 帧 12fps MJPEG AVI）、`tech_demo.y4m`（64×36 6 帧 12fps 原始 Y4M）。真实宿主启动自动扫描 4 个素材（展馆总计 46 件展品）。
- **时间线 `video` 轨道**：`TrackKind::Video` + `ClipKind::Video { clip_name, source_duration_s, source_in_s }`（`trit-animation 1` 新增 `"type":"video"`，与 skeleton/audio 相同的源偏移语义与严格校验），支持添加/移动/裁剪/波纹（单轨与全轨）/滚动/滑移/滑动/分割（右段 `source_in = (source_in + local) mod source_duration`）/波纹删除/复制/删除/撤销；`sample()` 不影响 3D 采样。剪辑内部绘制**真实胶片缩略图**（按源偏移取帧、按宽度 1–8 格、`UiImage` 输出），缺失素材显示斜纹占位并保留可编辑性。
- **`+视频` 按钮**（第三行 id 0x937，位于 `+音频` 之后）：每次点击按现有视频剪辑数循环从视频库取素材（库空时先生成内置演示片段），在当前播放头 0.05s 吸附添加到视频轨并记撤销，状态 `已添加视频剪辑 <name> @ x.xxs`；视频库为空且演示生成失败时给出提示。
- **拖放导入**：`trit-studio` 的 `DroppedFile` 按扩展名路由，`.avi/.gif/.apng/.y4m` 走 `EditorHostState::import_video_file`（解码 → 入馆 → 加时间线剪辑，日志 `host video imported: ...`），其它文件仍走原 GLB 模型导入不变。
- **展馆 · 视频馆**（`ExhibitCategory::Video`，第 9 分类，2×5 网格仍保持 5 行）：左侧视频列表带迷你胶片图标/收藏/搜索；右侧详情显示分辨率、帧数、fps、时长、容器/编码，提供 `播放/暂停`、`循环`、`上一帧`、`下一帧`、进度条与当前帧/循环/进度读数，主按钮 `添加到时间线视频轨`（发送请求，宿主下一帧加入时间线并记撤销）；中间舞台显示当前解码帧（`thumbnail_fit` → `UiImage`）、实时进度条、`帧号/总帧·时长·容器/编码` 徽章与 6 格可点击缩略胶片条（点击跳转进度）；`video_trigger/video_stop/video_toggle_play/video_toggle_loop/video_seek` 与 `advance(dt, reduce_motion)` 驱动播放/循环/低动效停止。
- **AI bridge**：`trit-gui` 新增 `timeline.add_video_clip { clip_name, source_duration_s, start_s? }`（共 24 个工具），`clip_summary` 输出 `type:"video"` 与 `clip_name/source_duration_s/source_in_s`。
- 截图（1280×800 真实宿主/视口进程；720×520 为自适应）：
  - [studio-host-video-timeline.png](studio-host-video-timeline.png)：`+视频` 在 0.0s / 2.2s / 4.4s 依次添加 `orbit.gif`、`pulse_grid.apng`、`sentinel_scan.avi`，第四轨 `视频 · Video` 显示三组真实胶片缩略图与片段名，状态 `已添加视频剪辑 sentinel_scan @ 4.40s`
  - [studio-host-exhibit-video.png](studio-host-exhibit-video.png)：展馆 · 视频馆（左侧 `orbit` / `pulse_grid` / `sentinel_scan` / `tech_demo`，中间 `sentinel_scan` 第 7/24 帧预览 + 进度条 + 6 格缩略胶片，右侧 3 行完整说明、`暂停`/`循环 关`/`上一帧`/`下一帧`/进度与 `第 7/24 帧 · 进度 25%`）
  - 同步重拍（分类新增视频馆后计数 46 件）：`studio-host-editor.png`、`studio-host-exhibit-icon.png`、`studio-host-exhibit-component.png`、`studio-host-exhibit-audio.png`、`studio-host-exhibit-audio-waveform.png`、`studio-host-exhibit-material.png`、`studio-host-exhibit-motion.png`、`studio-host-exhibit-720x520.png`
- 测试：app 全工作区 **197** 项通过（新增 `trit-video` 9 项引擎测试之外，`video_lib` 2、`animation_sequence::video_filmstrip_track_adds_edits_splits_and_roundtrips`、`editor_host::video_button_avi_import_filmstrip_and_video_hall_work`、`exhibit::video_exhibits_sync_play_seek_and_loop`、`studio::video_library_scans_imports_previews_and_plays_in_the_hall`）；`scripts/check.ps1` 全门禁通过（fmt + clippy -D warnings + test + 120 帧窗口验收 `final_hash=db52ee687584f30b`）。

## 旧通用场景接入（保留：`trit-window/src/scene_mode.rs` / `crystal_run.scene`）

> 实时窗口默认已切到上面的垂直切片；本节的 `SceneDemo` + `assets/scenes/crystal_run.scene`（17 实体）/ `build_demo_scene` 及旧测试全部保留，`slice` 复用其中的 `build_scene_instances` 实例转换与组件契约。

- **直接驱动的 `Scene`**：`SceneDemo::load` 用 `trit_editor::SceneDocument::open` 读取 `assets/scenes/crystal_run.scene`（`trit-scene 1` 文本：17 实体、7 根、72 组件，floor/tower 为根实体，`crystal-cluster` 父节点以 `[0,1600,0]` 平移，8 个晶体作为子实体通过层级变换得到世界坐标 `[x,1600,z]`；`rotated-sculpture` 父节点以真实 45° 偏航四元数 `[0,410903207,0,992008094]` 绕 +Y 旋转，子节点 `rotated-beam`/`rotated-post` 继承父朝向且 post 的局部 +X 偏移被旋转到世界 `+X/-Z`）。
- **渲染契约**：实体的 `render.asset`（`Int > 0`）指定 LSSMJ 资产材质，`render.half_mm`（`Vec3i > 0`）指定盒半尺寸；`SceneDemo::instances(frame)` 跳过无 `render.asset` 的逻辑/分组实体与 `visible=false` 实体，组合父级 `world_transform` 得到毫米平移，并把父级缩放的列长度折入半尺寸；朝向由根到实体的局部旋转逐级四元数相乘并归一化，非单位朝向写入 `InstanceSpec.rotation_q30`（单位朝向省略），由 `Runtime::frame_with_input_dt` 经 ViewAdapter 提交 `SceneFrame` 到 `SceneWgpuBackend`。LSSMJ 渲染层按 `InstanceView.rotation`（及 `prev_rotation` 插值）对盒体、静态/蒙皮模型、透明批次和 CSM 阴影统一应用旋转，主场景 normal/tangent 同步旋转；未新增第二个渲染器。
- **玩法与编辑器**：`SceneDemo::collect_nearby` 按与 World demo 相同的水平半径规则查找可收集实体，通过 `SceneDocument::apply_labeled("collect", SceneEditCommand::Despawn { entity })` 删除实体（稳定 ID 不复用、可撤销、留历史）；`restore_progress` 在崩溃恢复时删除前 N 个可收集实体；`Game`、自动存档、计时、暂停、重启与失焦规则两种模式共用。
- **资产校验**：`assets::validate_scene` 在启动时校验每个 `render.asset` 都能在 `lssmj-assets` 材质库中找到、`render.half_mm` 为正三维整数、`collectible` 为布尔且需要渲染资产、渲染/可收集实体有可计算的世界变换；旧 `validate_world` 保留不动。
- **UI 接入**：场景模式 HUD 实时显示 `ENTITIES / ROOTS / COLLECTIBLES`；暂停菜单显示 `MODE` 与场景统计，并提供模式切换按钮和更新后的中英文手册。`UiInput` 的 `shift_down / ctrl_down / clipboard` 已从 winit 事件与帧内剪贴板写队列接入，呼号输入框支持选区/拖拽、Shift 选区、Ctrl+A/C/X/V（应用内会话剪贴板，不是系统剪贴板）。
- **作者程序**：`cargo run -p trit-window --bin author_scene` 通过 `SceneDocument` 构建通用场景并原子保存 `assets/scenes/crystal_run.scene`；`author_level` 与 `assets/levels/demo.trit` 原样保留。

## 内容闭环与中文 UI

- 旧 World 关卡由 `trit-editor` 生成：`cargo run -p trit-window --bin author_level` 通过 `EditorDocument` 的 `AddStatic`/`SpawnBox` 编辑并原子保存 `assets/levels/demo.trit`；`TRIT_WINDOW_MODE=world` 下 `demo_world()` 直接 `World::load_scene` 该文件，原样保留。
- 资源由 `assets/assets.json` 声明：纹理 ID→PNG、模型 ID→GLB、asset ID→PBR 材质/纹理/模型绑定。场景模式使用 `assets/cook.project` → `assets/cooked/manifest.txt` + `assets/cooked/store` 的 cooked 链路（`CookedAssetRuntime`，`assets::validate_slice_scene` 同时校验渲染契约与 GUID 引用，`sync_asset_refs` 维护引用计数，30 帧间隔 `poll_and_apply_to_backend` 原子热切换，F10 重新 cook 后强制重载）；World 模式保留 `lssmj-assets::AssetHotReload` + `backend.apply_assets` 的旧 JSON 热重载与 `validate_world`。旧场景模式的 `validate_scene` 保留给 `SceneDemo` 与测试。
- 中文字体：`lssmj-ui::unicode::FontFace` 加载 `assets/fonts/NotoSansSC-VF.ttf`（OFL，回退系统 SimHei），用 fontdue 光栅化 R8 图集、rustybuzz 整形与贪心换行；`Ui`/`UiCanvas` 的 `unicode_label`、`rich_text_with_font` 支持混合中文/拉丁、颜色/字号/下划线/删除线/背景。场景后端的 glyph 层按图集版本缓存 GPU R8 纹理并在 HUD 之后绘制。暂停手册为中文富文本，呼号输入框下方用 Unicode 标签显示真实呼号（IME commit 保存 Unicode）。
- 产品化基础（日志、panic hook、崩溃标记/自动存档恢复、CI、打包、性能预算）见下一节。

自动抓图/实玩：

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File capture-window.ps1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File play-demo.ps1
```

## LSSMJ cooked 资产运行链路（`trit-cook-lssmj`）

- `PngImporter` 支持可选 `texture_id` 设置并额外输出 `texture_id` artifact；`GlbImporter` 支持可选 `model_id` 设置并额外输出 `model_id` artifact（无设置时旧产物不变，仍为 `image.png`/`model.glb` v1）。
- `build_lssmj_assets(&trit_assets::RuntimeAssetLibrary)` / `LssmjAssetLoader`：把 cooked `rgba8`（`TRITIMG1`）加载为 `ImageAsset` → `TextureLibrary`，cooked `glb` 加载为 `ModelAsset` → `ModelLibrary`，材质清单 `manifest` 经 `AssetManifest::from_json` 写入 `MaterialLibrary`/`bind_model` 并做 `AssetLibrary::validate` 闭环；缺失/重复 numeric id、未 cook 的纹理/模型、坏图/坏 GLB/坏清单均返回 `LssmjLoadError`。
- `LssmjAssetHotReload`：包装 `trit_assets::RuntimeHotReload`，manifest 变化后先完整重建 LSSMJ 库再原子替换；runtime 层或 LSSMJ 重建失败保留旧 `AssetLibrary` 并记录 `last_error`，`reload_now()` 可强制重试；无变化 poll 返回 `None`。
- 测试：`cargo test -p trit-cook-lssmj --offline` 共 42 项通过（旧 18 + 新增 24，含 50-app 真实 fixture 端到端 3 纹理/1 模型/10 材质与热重载增删/坏产物回退）。

## 当前边界

- 场景是 PBR 小场景渲染：GGX/Cook-Torrance、metallic/roughness、base-color/法线纹理、emissive、透明排序、IBL、3 级 CSM（practical split + texel snap，3×2048²，阴影距离 80m）与级间软混合、实例化盒体/模型批处理、GPU 骨骼蒙皮（4 权重 palette storage buffer）、HDR SSAO/TAA/DOF/泛光/曝光/暗角/确定性颗粒/ACES；仍无点光、阴影级联硬件光追或通用 glTF 多材质/纹理解码。
- 通用场景渲染适配把世界平移、父级缩放（盒体半尺寸按列长度缩放）和层级旋转四元数折入 `InstanceSpec`，LSSMJ 盒体/模型实例按四元数旋转（主 pass、透明、静态/蒙皮、阴影一致）；非均匀父级缩放叠加旋转子节点会产生剪切，无法用纯四元数+局部半尺寸精确表达，当前按组合朝向和轴长度近似；实体需要 `render.asset`/`render.half_mm` 才会绘制，其他组件为通用数据。场景模式的仿真由 `SliceSession` 的固定步 `SceneRuntime` 系统驱动（巡逻/自转/拾取/脉冲/任务），没有自动物理 tick；World 模式仍由应用层 `collect_nearby` 修改 `World`。
- 网格管线读取 glTF 2.0/GLB 的首个 mesh/skin/animation（首个 clip），CPU `evaluate` 与 GPU `gpu_skin_frame` 共用采样逻辑；实例旋转已支持，但仍不支持 morph、多个 clip 混合、多 primitive 独立材质、逐实例非均匀缩放。
- UI 工具具备裁剪、单区域滚动、自动换行、IME 提交/预编辑、富文本、Unicode 图集/整形，`text_input_with_font` / `text_area_with_font` 支持选区/鼠标拖拽/Shift 扩展、Ctrl+A/C/X/V 剪贴板写队列、多行换行与软换行、上下行保持列、垂直滚动、只读模式；`FontFamily` 支持多字体回退且所有 glyph 进入同一 R8 图集页；双向文本是按强 RTL/LTR 分 run 重排的简化实现（不含完整 UAX#9 嵌入/括号/镜像字形）。单 atlas 页满时仍报错，不做多页；应用目前把剪贴板接到会话内缓冲，未读取系统剪贴板。
- 资产热重载是主线程轮询内容指纹后整库重载，无后台线程/文件通知/增量 GPU 更新；清单不处理外部 URI/data URI。cooked 切换由 `CookedAssetRuntime` 保证后端接受前不提交，但热切换后若场景引用失效（GUID 消失）只会记录 `missing_refs`/`asset_issues` 并在渲染/校验时报错，不会自动回滚到上一代库；按 F10 重新 cook 会重新读入完整 manifest。
- 玩家移动仍是应用层相机运动规则，没有重力、碰撞求解或角色物理，物理引擎源码未改；切片只做水平距离拾取与轨道/自转运动学。联机时相机驱动预测的玩家槽位变换，服务端校验所有权、规范组件值、场馆/高度边界和 500mm/命令步长，不是物理碰撞或完整反作弊。
- 音频只到无设备的空间事件/混音层（`trit-audio::SceneAudio` + `SliceAudio` 合成 PCM 与统计），不打开真实音频设备、不播放声音。
- 联机切片使用 `assets/net` 的开发自签证书与开发 PSK，仅适合本地/内网 demo；服务端预生成 16 个玩家槽位（对应进程生命周期内 client id 1..=16），不提供跨进程会话/槽位复用、房间匹配、聊天、观战或在时延迟补偿；50-app 只接入 direct UDP（需服务端 `--udp-bind`/host 默认与客户端 `TRIT_WINDOW_NET_UDP=1`），未把引擎的 NAT 中继配置接到窗口 app；远端玩家以简化 GLB 晶体/盒体外观渲染，无玩家角色网格。

## 产品化基础：日志 / 崩溃恢复 / 自动存档 / 性能预算 / CI

### 诊断模块（`trit-window/src/diagnostics.rs`）

- **会话日志 `FileLogger`**：`FileLogger::new(dir)` 创建 `<dir>/logs/`，以追加方式打开 `session-<unix_secs>-<pid>.log`（同一会话重开继续追加）。每条记录一行：`UTC(RFC3339) LEVEL TARGET MSG`，例如 `2026-12-17T03:18:46Z INFO window resize applied: 1024x768`（UTC 由 `std::time` 换算公历，不依赖第三方库）。单条消息上限 1024 字符（超出截断加 `...`），换行/回车/制表符转义为 `\n`/`\r`/`\t`；单会话日志上限 4 MiB，超出后静默停止写入；每次打开自动清理旧会话日志，只保留最近 5 份（按零填充时间戳文件名排序；`logs/` 中的归档崩溃标记等非 `session-*.log` 文件不受影响）。目录创建/打开/写入失败一律降级为静默 no-op，不 panic。
- **panic hook `install_panic_hook(logger)`**：panic 时写 `ERROR panic panic at <file>:<line>:<col>: <payload>` 到日志，并向 stderr 输出一行 `[trit-window] panic captured at ...`，随后链式调用原有 hook——默认 panic 输出、退出码 101 与 `panic=abort` 终止行为全部保留。
- **崩溃标记 `CrashMarker`**：`CrashMarker::begin(dir)` 写 `<dir>/running.marker`（`pid=`、`session=`、`started_unix=`、`started_utc=`）；正常退出由 `Drop` 删除。`CrashMarker::check_previous(dir) -> bool` 在下次启动发现残留标记即说明上次异常退出，并把残留标记归档为 `logs/crashed-<unix>-<pid>.marker`（无法归档则删除），二次检查不再重复报告。
- **自动存档 `AutoSave`**：`<dir>/autosave.txt`，`key=value` 文本：`version=1`、`callsign`、`score`、`total`、`remaining_ns`、`elapsed_ns`、`pos_x_mm`、`pos_z_mm`、`saved_unix`。写入是原子的：先写同目录临时文件 `autosave.txt.tmp-<pid>` 并 `sync_all`，再 rename 覆盖 `autosave.txt`（失败会清理临时文件）；读取对缺失文件返回 `Ok(None)`，对损坏/缺 `remaining_ns`/字段非法/版本不符返回 `InvalidData` 错误，不影响启动。`should_save(last, now)` 提供「首次立即保存、之后按 interval」的节奏判断。

### `main.rs` 接入

- **数据目录**：默认是当前工作目录（`cargo run` / `play-demo.ps1` 下即 `50-app/`；发布包内即 exe 所在目录），可用环境变量 `TRIT_WINDOW_DATA_DIR` 覆盖（验收脚本用它把运行态隔离到系统临时目录）。`logs/`、`running.marker`、`autosave.txt` 与 `saves/`（运行时检查点 `autosave`/`quick` 槽位，每槽保留 3 代）都在该目录下。
- **启动顺序**：初始化 `FileLogger` → 安装 panic hook → 在写本会话 marker 之前调用 `CrashMarker::check_previous` 做崩溃检测 → 读 `autosave.txt` → 创建事件循环 → `CrashMarker::begin` → 进入游戏。启动行记录版本、pid、数据目录、会话日志路径、自动存档路径与周期。
- **崩溃恢复最小闭环**：仅当「上次残留 `running.marker`」且「`autosave.txt` 可读且 `remaining_ns > 0`」时，stdout 打印 `CRASH RECOVERY AVAILABLE`；运行时就绪后自动恢复并在 stdout/日志打印 `crash recovery applied: ...`：
  - `callsign` 清洗为 ≤16 字符、无控制字符、非空（空则 `PILOT`）；
  - `score` 夹取到 `total - 1` 以内，剩余时间夹取到 `[1 ns, 60 s]`，令 `elapsed = 60 s - remaining`，从而保证恢复后 `state=Playing` 且 `remaining > 0`；
  - 同步把世界里前 `score` 个晶体移除，使剩余晶体数与分数一致；场景模式优先读 `saves/autosave` 运行时检查点（完整恢复场景/资源/计时器/有状态系统/精确已拾取晶体），不可用或已结束时回退到上述 `autosave.txt` 文本规则并同步切片计时器/时钟；
  - 玩家位置不恢复（保持出生点；存档中的坐标仅用于上报）。
  - 无残留 marker 的正常启动绝不恢复；`remaining_ns == 0` 的过期存档会打印 `crash recovery skipped: ...` 并全新开始。
- **运行期自动存档**：仅在 `Playing` 时保存——进入游戏首帧立即写一次，此后每 5 秒一次；收集晶体当帧强制保存。场景模式同时写 `autosave.txt` 与 `saves/autosave` 运行时检查点（`TRITRUNTIMESAVE 2` 容器 + checkpoint v2 有状态系统）。写失败只记 `WARN autosave`/`WARN save`，不影响游戏。
- **退出清理**：正常退出（`TRIT_WINDOW_FRAMES` 验收退出、Esc、暂停菜单 QUIT、关闭窗口）在 `finish_clean()` 中清空 `autosave.txt` 并删除 `running.marker`；panic 展开时 `App::drop` 检测到 `std::thread::panicking()` 会故意泄漏 marker，事件循环返回错误时同样保留 marker 与 autosave，供下次启动检测与恢复。
- **stdout 兼容**：`VALIDATION ...`、`frame=...`、`state -> ...`、`window ready ...` 等原有输出格式保持不变（并镜像进会话日志）；`play-demo.ps1` 的正常流程从 0 开始、结束时无残留 marker/autosave，行为不变。
- **测试**：`diagnostics.rs` 13 项；`main.rs` 2 项（恢复不变量、`game_from_slice` 分数/时钟/胜-负终态映射）；`game.rs` 3 项；`scene_mode.rs` 7 项（旧通用场景保留）；`assets.rs` 5 项；`slice.rs` 9 项（场景结构、系统行为、checkpoint v2 存档/读档确定性、回放录制/校验、计时器胜负、回退恢复、积累器/螺旋保护）；`slice_audio.rs` 6 项（合成 clip、空间声像/听者偏航/实体移动、一次性事件与循环 voice、重置、块大小钳制、错误转换）；集成测试 `tests/slice_assets.rs` 2 项（cooked 引用计数/实例/热重载原子性与重试、GUID/十进制文本引用与未解析引用报告）；`cargo test --workspace` 共 118 项通过（lib 28 + bin 15 + 集成 2 + `trit-cook-lssmj` 73）。

### 脚本（`scripts/`，兼容 Windows PowerShell 5.1 与 PowerShell 7）

| 脚本 | 行为 |
| --- | --- |
| `scripts/check.ps1` | `cargo fmt --all -- --check` → `cargo clippy --workspace --all-targets -- -D warnings` → `cargo test --workspace` → debug 构建 → 120 帧窗口验收（`TRIT_WINDOW_FRAMES=120`、`TRIT_WINDOW_IGNORE_FOCUS=1`、独立临时 `TRIT_WINDOW_DATA_DIR`、默认 180 s 超时；校验退出码 0 且 `VALIDATION` 行含 `frames=120 submitted=120 failures=0 resize_seen=true`）。任一步失败打印原因（含会话日志尾部）并以非零退出。 |
| `scripts/perf-budget.ps1` | 依次跑 120 与 300 帧窗口验收，解析 `elapsed_ms` 与 `submitted`，计算 `avg_frame_ms = elapsed_ms / submitted`；任一运行超过 `-MaxFrameMs`（默认 `25`）即以非零退出。每次运行的 `frames/submitted/failures/elapsed_ms/avg_frame_ms/budget_ms/within_budget/validation_line` 与总体 `within_budget` 写入 `perf-report.json`（默认 `50-app/perf-report.json`，可用 `-ReportPath` 覆盖；`-Profile release` 可切发布构建）。 |
| `scripts/package.ps1` | `cargo build --release -p trit-window --bin trit-window`，在 `50-app/dist/trit-window-<ver>-windows-x64/`（版本取自 `trit-window/Cargo.toml`，可 `-Version` 覆盖）组装便携包：`trit-window.exe`、`assets/**`（递归复制，跳过 `*.tmp`/`*.cache`/`*.log`/`Thumbs.db`/`desktop.ini` 及 `target`/`.git`/`node_modules`/`cache` 等缓存目录）、`README.md`、空 `logs/`、`SHA256SUMS`（对包内除自身外每个文件一行 `<sha256小写>  <正斜杠相对路径>`，LF、无 BOM）。只重建 `dist/` 下的目标包目录，不触碰其它目录。 |

- 公共逻辑在 `scripts/lib/validation.ps1`（定位 target 目录、构建、带超时运行并解析 `VALIDATION`、清理临时数据目录）。
- 验收运行通过 `TRIT_WINDOW_DATA_DIR` 把 `logs/`、`running.marker`、`autosave.txt` 写入系统临时目录，并在脚本 `finally` 中删除，仓库不残留运行垃圾；`perf-report.json`、`dist/` 已在 `.gitignore` 中忽略。
- 本机实测（Windows PowerShell 5.1，debug 构建，RTX 4060 Ti）：`check.ps1` 通过，120 帧 `submitted=120 failures=0 resize_seen=true`；`perf-budget.ps1` 120 帧 `elapsed_ms≈1953 / 120 = 16.3 ms`、300 帧 `elapsed_ms≈4973 / 300 = 16.6 ms`，均 ≤ 25 ms（`perf-report.json` 为对应一次运行的原始记录）；`package.ps1` 产出 `dist/trit-window-0.1.0-windows-x64/`（10 个文件 + `SHA256SUMS`，约 25.8 MB），包内 release exe 120 帧验收同样通过。

### CI（`.github/workflows/ci.yml`）

- **`static`**（托管 `windows-latest`，不依赖 LSSMJ/30-engine）：检查产品化/切片文件存在（含 `slice.rs`/`slice_audio.rs`/`tests/slice_assets.rs`/`assets/cook.project`/`assets/cooked/manifest.txt`/`assets/scenes/crystal_slice.scene`）、`.gitignore` 含 `dist/ logs/ autosave.txt running.marker saves/ perf-report.json target/`、`scripts/**/*.ps1` 可被 PowerShell Parser 解析、`trit-window/Cargo.toml` 可读到版本号；job summary 明确声明「仅静态检查（布局/.gitignore/脚本语法），不编译不运行」。
- **`windows-build`**（条件 job，`if: vars.LSSMJ_AVAILABLE == 'true'`）：`runs-on: [self-hosted, windows, x64]`，依次检查 `LSSMJ_PATH`（仓库变量，默认 `D:/KF/LSSMJ-window`）下存在 `crates/lssmj-view/Cargo.toml`、工作区上级目录存在 `30-engine/code/crates/trit-runtime/Cargo.toml`、`rustc >= 1.89`，随后运行 `scripts/check.ps1` 与 `scripts/perf-budget.ps1 -MaxFrameMs 25`。
- **不假绿**：`LSSMJ_AVAILABLE` 未设为 `true` 时 GitHub 将 `windows-build` 显示为 **skipped**（不是通过）；开启后若 LSSMJ 或 `30-engine` 检出缺失，job 在 summary 写出 `NOT RUN` 说明并以 `::error` 失败退出。
- **启用条件**：仓库 Settings → Secrets and variables → Actions → Variables 设置 `LSSMJ_AVAILABLE = true`（必需）与 `LSSMJ_PATH`（可选，默认 `D:/KF/LSSMJ-window`）。自托管 runner 需具备完整布局：本仓库检出目录的上级目录有 `30-engine/code`，外部 LSSMJ 集成 worktree 位于 `LSSMJ_PATH`，且有可创建窗口的桌面会话与 GPU。Rust 工具链需 1.89+（本机实测 1.100.1）。
- **本地 / 手动**：本机直接运行 `scripts/check.ps1`、`scripts/perf-budget.ps1`、`scripts/package.ps1`；`act -j static` 可在本地 Docker 跑静态 job；`windows-build` 依赖 Windows 窗口与外部检出，Linux 容器里的 `act` 不适用，用 GitHub 的 `workflow_dispatch` 在自托管 runner 上手动触发（或直接在该机器运行脚本）。

### 当前边界（产品化）

- 不做：远程上传/发布、代码签名、安装器、自动更新（updater）、遥测或远程崩溃上报；`package.ps1` 只产出未签名的本地便携目录包与 `SHA256SUMS`，分发前需自行校验/签名。
- 日志为本地纯文本文件，无压缩归档；会话日志上限 4 MiB、保留最近 5 份。单机存档：场景模式运行时检查点（`saves/autosave`、`saves/quick`，每槽最多 3 代）优先用于崩溃恢复，旧 `autosave.txt` 仅作兼容回退；文本回退不恢复玩家位置/视角且按数量移除前 N 个晶体；运行时检查点也不包含相机位置/AP 侧输入脚本；F5/F9 只有手动槽位 `quick`。
- 性能预算是脚本门禁，不是引擎内建限帧：指标取自 `VALIDATION` 行的 `elapsed_ms / submitted`（debug 构建、含首帧与窗口起步开销），阈值由 `-MaxFrameMs` 决定。