# TRIT Liquid Glass GUI / Studio / AI 详细方案 v1

> **实现校正（当前代码状态）**：编辑器改为**双进程架构**——`trit-studio` 是编辑器宿主进程（桌面式 Liquid Glass UI：顶栏/物资栏/检查器/视口外框/底部动画组，5 块真实 `GlassSurface`，不渲染 3D 场景），`trit-studio-viewport` 是独立 3D 视口/渲染进程（winit 窗口 + `SceneWgpuBackend` + `Runtime`，只渲染 3D 与极简选中框，不含编辑器面板 UI）；宿主在自身 GPU 初始化后启动视口进程，用 `SetParent`/`SetWindowPos`（`viewport_embed.rs` + `windows-sys`）嵌入中央视口，并通过 stdin/stdout 行 JSON 协议（`editor_protocol.rs`：宿主 `Sync/ReloadModels/Shutdown`，视口 `Ready/SelectActor/ActorMoved/CameraChanged/WheelScale/Key/Error`）同步场景/相机/骨骼时钟/选择。**动画组**（`animation_sequence.rs` + 宿主底部面板）为类剪辑非线编时间线：3 类轨道（角色骨骼 SentinelSway 片段、主角变换关键帧、镜头环绕关键帧），支持秒/半秒刻度尺、片段移动（0.05s 吸附）、右边缘裁剪、关键帧拖动、播放头 scrub、播放/暂停/循环/0.5x-2x/复制剪辑/删除剪辑/为选中角色追加轨道；播放与 scrub 在宿主采样后经 `Sync` 驱动视口进程（已实机验证播放、scrub、剪辑裁剪与跨进程同步）。引擎层保留 `lssmj-glass`（材质+动效）、`lssmj-scene-wgpu`（玻璃/图片叠加/GPU 蒙皮/ModelInstance.scale）与 `trit-view-adapter::shape_hint` 模型缩放提示；模型导入、骨骼 clip 0 播放、相机环绕、搜索/资产/检查器沿用并迁到宿主/视口分工。**仍未实现**：多 clip 交叉混合、曲线/贝塞尔手柄、音频/视频轨道、图标馆/组件状态矩阵/音频展品、在线 AI bridge；物理求解器与真实音频设备仍不做 时间线现已支持 `trit-animation 1` JSON 持久化（工具栏 `保存/读取` 与 `Ctrl+S/Ctrl+O`，默认文件 `assets/animations/studio_sequence.motion.json`，启动自动读取并严格校验，契约见 `docs/ANIMATION_CONTRACT.md`）、64 步快照撤销/重做（`Ctrl+Z/Ctrl+Y`，每次拖动/按钮编辑一步）与损坏文件回退。 时间线随后补齐专业编辑：双行头部（传输行 + 编辑工具行：撤销/重做/保存/读取/复制/删除/+角色/分割/+关键帧/-关键帧/缩放-/缩放+/适应/平移）、视图缩放/平移（Ctrl+滚轮锚点缩放、滚轮平移、自动主/次刻度与视图裁剪、播放头自动跟随）、片段分割（变换/镜头在分割点补边界关键帧）、播放头处从当前角色姿态/相机加关键帧、点击选中关键帧（金色高亮）与删除；拖拽撤销快照改为首次实际移动时才记录，单击选中不产生空撤销步。 时间线随后进一步补齐：三行头部（新增吸附/选择状态行）、空白拖动框选与 Shift 加选多关键帧、整组刚性拖动与批量删除（每片段保留至少 1 键）、四类吸附源（可见刻度网格/其它关键帧/播放头/游标标记）与淡出吸附胶囊、右键上下文菜单（删除/全选/清空选择/分割/加键/复制/删除剪辑/设置播放头/设置与清除游标）；引擎 `lssmj-scene-wgpu` 新增 `set_ui_overlay` overlay HUD 层（基础 HUD 字形之后再画矩形+字形，参与帧哈希），用于不透明菜单与吸附/游标胶囊覆盖底层文字。 随后补齐曲线编辑器与多 clip 交叉混合：曲线视图（频道条、直线/阶梯/缓动/贝塞尔插值、每频道贝塞尔入/出手柄、点位拖动+时间吸附、Shift 多选、JSON 可选 interp/handles 兼容旧文件）；同轨道重叠片段线性交叉淡入淡出并混合 transform/camera（skeleton 混合动画时钟），轨道显示交叉混合带与 A/B 百分比胶囊。引擎与游戏 UI 自适应/视觉同步升级：宿主与游戏支持 `TRIT_WINDOW_SIZE=WxH`；宿主双轴缩放布局（`min(height/600, width/960)`）、视口标题/状态自适应裁剪、角色卡帮助区圆角安全边距与提示截断；游戏 `stage_layout` 双轴缩放、HUD 顶部/底部深色信息带+发光进度条/自适应缩放/截断、暂停菜单定制主题/自适应控件高度/模式行截断/ASCII 标签/暂停时隐藏提示带；`glass.wgsl` 增加斜向内部扫光、边缘冷色辉光、虹彩描边与镜面弧光，宿主 5 面板使用独立调校的 squircle/高饱和模糊/折射/强边缘光 GlassStyle，按钮增加外发光环与顶部高光。 游戏主窗口随后也接入真实 Liquid Glass HUD：顶部信息卡与底部按键卡为 `lssmj-glass` 面板，暂停时隐藏 HUD 并显示独立玻璃暂停大卡 + 半透明深蓝青色主题（玻璃后可见模糊 3D 场景），HUD 文本按宽度自适应缩放/截断。 随后完成全界面 UI 自适应 / 越界重叠 / 玻璃质感审计收尾：视口 HUD 位图字形不再低于 1.0×（紧凑标签 1.35× 优先、两行 ASCII 提示 `|` 取代 `·`、选中框地标 0.75×，新增 `viewport_hud_text_stays_legible_and_inside_bounds` 单测）；宿主角色卡/动作面板按可用高度纵向 fit、状态栏宽度裁剪（`layouts_fit_narrow_short_and_large_windows` 覆盖 720×480..1920×1080）；游戏暂停菜单去掉平铺 `ui.panel` 直角底板与深色填充，改由 `GlassCanvas` 独占圆角玻璃卡片，`game_pause_layout` 把控件内缩到圆角安全区并给 `现场手册` 内嵌边框滚动视口预留底部 `bottom_pad`（640×480 / 800×600 隐藏手册，`game_pause_card_content_clears_glass_edges_and_manual_scroll_fits` 单测覆盖 640×480..1920×1080）；1280×800 / 1024×700 / 900×760 / 720×520 真实场景与 720×520 曲线视图、1024×768 / 640×480 暂停菜单均已重拍截图，`scripts/check.ps1` 全门禁 178 项测试通过。 随后补齐时间线高级剪辑三项：① 双 clip 骨骼姿态混合——`Sample` 报告 `skeleton_blend`（主导 actor 权重最高的两个片段 A/B 及各自 clip-local 时钟与 `weight_b`），宿主经 `Sync.anim_blend` 下发；视口调用 `SceneWgpuBackend::set_pose_blends(&[PoseBlend { entity_id, time_a_s, time_b_s, weight_b }])`；`lssmj-scene-wgpu` 的 `ModelInstance` 扩展为 60 字节（`pose_a_base/pose_b_base/pose_mix` 三个新顶点属性，location 10/11/12），每个蒙皮模型的调色板缓冲可容纳 8 组 A/B 调色板对（`MAX_SKIN_POSE_GROUPS`），`prepare` 按实例 `(time_a, time_b)` 分组调用 `gpu_skin_frame` 并上传，主通道与 CSM 阴影蒙皮的 `skin_main_vertices/skin_shadow_position` 按 `(1-mix)·A + mix·B` 混合矩阵后做 LBS/法线/切线；`frame_data_hash` 纳入姿态字段，旧单 clip 路径（无 blend 或 `mix=0`）保持采样一致；② 非线性交叉混合曲线——`FadeCurve { Linear, Smooth, EaseIn, EaseOut }` 存在进入剪辑的 `fade_curve`（serde 默认省略 linear，旧 JSON 兼容），重叠区间后段权重 × curve(u)、前段 × curve(1-u) 后归一化；选中重叠剪辑时第二行出现 `混合 <曲线>` 按钮循环切换（记撤销），骨架轨重叠胶囊显示 `姿态混合·<曲线> A xx% ⇄ B xx%`、其它轨 `交叉混合·...`，过窄时回退短标签/小字号；③ 波纹/滚动/滑移剪辑——第二行新增互斥工具按钮 `波纹 / 滚动 / 滑移`：波纹拖动右边缘联动同轨后续片段并夹取时间线末尾；滚动拖动相邻相接片段的接缝手柄（左段时长与右段起点/时长同步，右段 skeleton `source_in_s` 环绕偏移、keyframe 重定基补边界键保持内容对齐）；滑移拖动片段主体移动源内容（skeleton `source_in_s` 环绕偏移 + `源 +x.xxs` 徽标/波形相位；keyframe 片段按尾部余量右移并补首值边界键）；`ClipKind::Skeleton` 新增可选 `source_in_s`（默认 0、参与采样/分割/校验），关键帧裁剪改为丢弃越界键并补新边界采样键，`trit-animation 1` 始终可保存/读取；新增 app 单测 4 项（`skeleton_overlap_reports_dual_clip_pose_blend`、`nonlinear_crossfade_curves_reshape_overlap_weights`、`ripple_roll_and_slip_edits_keep_content_and_bounds`、`edit_tools_ripple_roll_slip_and_fade_chip_drive_the_sequence`）与引擎 `pose_blends_attach_per_instance_clocks_and_sanitise_inputs`，app 总测试 178 项、`lssmj-scene-wgpu` 71 项；新增真实场景截图 `studio-host-crossfade-curve.png`、`studio-host-edit-ripple.png`、`studio-host-edit-roll.png`、`studio-host-edit-slip.png` 并刷新 `studio-host-editor.png`。 随后完成引擎级 v1.1 补全：新增零依赖 `trit-physics`（3D 刚体：球/有向盒/胶囊、SAT 15 轴+面裁剪≤4 接触点/边-边、顺序冲量+库仑摩擦+阈值恢复+阻尼、精确四元数积分、分裂冲量位置修正、逐位确定性；13 项测试+doctest、`physics_demo` 示例）；新增零第三方依赖 `trit-audio-device`（Windows WASAPI 共享模式事件驱动渲染流，原始 COM FFI，f32/PCM16/PCM32、任意声道、`WavSink` 离线 WAV、`StreamResampler`，非 Windows 返回 Unsupported；3 项测试+doctest，真实端点 `--ignored` 本机通过并实测 48000 Hz 2ch F32 32-bit buffer=9600 frames）；`trit-anim` 新增 FABRIK IK 求解器（`IkSolution`/`solve_ik_chain`/`solve_ik_chain_scene`：精确骨长、不可达拉伸、极向量绕根→效应器轴旋转弯曲平面、权重混合、`tests/ik_solver.rs` 6 项）；`trit-runtime` `layers` 测试补入 `trit-physics`/`trit-audio-device`/`trit-media` 并通过；50-app 新增 `trit-gui` AI bridge（MCP JSON-RPC 2.0 over stdio + `call` 单次 CLI，19 个时间线工具直接复用 `AnimationSequence`，单测覆盖往返/波纹/滚动/滑移/双 clip 混合采样/保存读取），游戏窗口通过 `DeviceAudio` 接入真实音频输出（默认端点打开、循环环境音、暂停静音、World 模式关 loop、事件提示音镜像、无设备时记录日志并静默回退，日志实测 `audio output device opened: 48000 Hz 2 ch F32 32-bit buffer=9600 frames` 与 800×600 101 帧正常退出）；app 测试 181 项、`scripts/check.ps1` 全门禁通过 `final_hash=97c8cb34067bb358`（`fmt` 改为 `cargo fmt -p trit-window -p trit-cook-lssmj -- --check` 避开 Windows rustfmt 命令行长度限制）。

> 需求锚点：按 Apple 26 代（iOS 26 / macOS 26）Liquid Glass 的视觉与动效气质来做，纯黑舞台，特效/动作/贴图全部可拆开精调；新手门槛尽量低；提供所有美术素材（UI 图标、动作、材质、模型等）的专门展览/工坊；整套状态必须能被 AI 读写。物理求解器、真实音频设备不做。（v1.1 起已补全：`trit-physics` 3D 刚体求解器、`trit-audio-device` WASAPI 输出、`trit-anim` FABRIK IK 求解器与 `trit-gui` MCP AI bridge；视频导入/解码/时间线仍不做。）
> **v1.2 实现校正（2026-12-20）**：时间线补齐跨轨波纹（`ripple_trim_clip_all_tracks`，UI 为 `波纹` 工具 + Shift 拖右边缘，状态 `波纹剪辑 · 全轨 ...`）、波纹删除（右键菜单 `波纹删除剪辑` / `ripple_delete_clip`）、滑动（`slide_clip` + 第二行第四个互斥工具 `滑动`，前后紧贴邻居吸收移动，右邻源偏移/关键帧重定基保持时间线内容锚定）、超过两段的骨骼姿态混合（宿主 `SampledSkeletonBlend.poses[4]` + `pose_count`，协议 `ViewportAnimBlend.times_s/weights` 可选字段兼容旧 A/B，引擎 `PoseMix`/`set_pose_mixes` + `ModelInstance` 80 字节四槽 palette，主通道与 CSM 阴影按归一化权重混合最多 4 个 LBS 矩阵；GPU 离屏蒙皮 smoke 本机通过）、自动钳制切线（`KeyInterp::AutoClamped` 单调三次 Hermite，无过冲 + 琥珀派生手柄）、六种曲线模板（`CurveTemplate` + `apply_curve_template` + 曲线顶栏 `模板 <名称>` 芯片）、音频波形轨道（`TrackKind::Audio`/`ClipKind::Audio`、`+音频` 按钮循环添加 5 个合成 clip、`slice_audio::waveform_peaks` 160 段真实峰值绘制、支持滑移/滚动/裁剪/分割/删除/JSON 校验）。新增顶栏第三模式 **展馆（Exhibit）**：进入时隐藏嵌入视口子窗口（`viewport_embed::set_child_visible`），宿主渲染三栏 2D 展馆（左分类 2 列 + 42 件展品列表/收藏/搜索/滚轮滚动，中预览舞台，右详情与参数），补齐 **图标馆**（12 个自有 24×24 矢量图标、Icon Lab 尺寸/线宽/填充/多尺寸玻璃砖）、**组件馆**（8 类组件 × 8 状态矩阵可点击预览）、**音频馆**（5 个合成音频真实波形/包络、触发/停止/循环/空间声像/峰值模拟），并接入材质馆（4 预设样本卡 + 8 参数 + 应用）、动效馆（曲线图 + 跟随卡 + 重播/循环/倍速）、图片缩略图与 3D 展台构图。其余展品/交互与 1280×800、720×520 实机截图见 `README.md`「时间线/展馆补全（v1.2）」。**仍未做/仍不做**：视频导入/解码/时间线；独立 2D 图形画布工作区；任意 token 的独立玻璃参数编辑器（材质馆仅展示预设参数并一键应用）；宿主音频试听为静音波形/包络模拟（真实设备输出仅在游戏窗口 `DeviceAudio`）。app 全工作区 190 项测试 + `scripts/check.ps1` 全门禁通过。
> **v1.3 实现校正（2026-12-20）**：补齐视频导入、解码与时间线。引擎新增无头 `30-engine/code/crates/trit-video`（GIF/APNG/MJPEG·RGB AVI/Y4M → 有界 RGBA8 帧序列、逐帧时长与缩略图，含 frame/dimension/memory 上限与 `VideoError`；`trit-runtime` `layers` ALLOWED 纳入，全工作区 292 套件 2381 项通过）。50-app 新增 `video_lib`（启动扫描 `<assets>/videos`、拖放导入、缩略图缓存、内置程序化 Y4M 演示兜底）、`TrackKind::Video`/`ClipKind::Video` 与 `trit-animation 1` `"type":"video"`（与 skeleton/audio 相同的源偏移/裁剪/波纹/滚动/滑移/滑动/分割/源偏移/严格校验）、第三行 `+视频` 按钮、时间线真实胶片缩略图（按源偏移取帧、缺失素材斜纹占位）、拖放 `.avi/.gif/.apng/.y4m` 导入并自动入轨、展馆第 10 分类 **视频馆**（解码帧预览舞台 + 进度条 + 6 格可点击胶片 + 播放/暂停/逐帧/循环 + 进度/编解码元数据 + `添加到时间线视频轨` 主按钮，展品总数 46 件）、`trit-gui` 新增 `timeline.add_video_clip`（24 工具）。真实素材 `assets/videos/{orbit.gif,pulse_grid.apng,sentinel_scan.avi,tech_demo.y4m}` 随仓；截图 `studio-host-video-timeline.png`、`studio-host-exhibit-video.png` 并重拍展馆/默认编辑/720×520 截图。app 全工作区 196 项测试 + `scripts/check.ps1` 全门禁通过（当时 `final_hash=7d42bdd18bf0b170`；v1.4 重做为 197 项与游戏 `db52ee687584f30b`）。**仍不做**：H.264/HEVC/AV1/VP9 等编码、MP4/MKV/WebM 容器、音视频同步解码/硬件加速、AVI 音轨；独立 2D 图形画布工作区、任意 token 的独立玻璃参数编辑器仍不做；音频馆为静音模拟（真实输出仅游戏窗口 `DeviceAudio`）。

> **v1.5 液态玻璃重做 + 时间线瘦身（2026-12-20）**：按 Apple iOS 26 Liquid Glass 标准重做观感——纯黑舞台、玻璃体为"顶部受光的透明白 + 发丝级亮边 + 抬起阴影 + 顶部高光线 + 顶部柔光带"（`studio_ui::paint_glass_plate` 新增 top sheen），选中态为受光玻璃而非任何色相，只有内容（轨道片段/外观色块）保留颜色；时间线面板/弹出层/右键菜单改为不透明纯黑内容面板（`paint_solid_panel`），时间线细节保持但不再透。**时间线从三行 ~26 个按钮瘦身为两行**（`撤销 / 重做 / 分割 / +关键帧 / -关键帧 / 曲线 / 吸附 / 更多` + 右侧状态提示；表头 68→46，轨道区多出约 29px），其余全部控件移入**`更多` 溢出面板**（向下展开在时间线区域内、不透明纯黑、按 `文件 / 剪辑 / 工具 / 吸附源 / 视图` 五行分组、按钮即原工具栏按钮、点击即执行并关闭），面板点击不再穿透到时间线（`handle_timeline_popover_input` 返回是否消费输入）；游标标记存在时第二行临时出现 `清除游标 x.xxs`，无游标不占位。视口 chrome：选中角色读数标签改为按 chrome 面板避让（`place_readout` 依次尝试上/下/右/左并跳过与任何玻璃胶囊相交的候选，冲突则缩字、仍冲突则不画），底部提示放不下时退化为短句；视口头部模式胶囊不再被视图胶囊挤压。截图 `studio-host-editor.png`、`studio-host-timeline-more-popover.png`、`studio-host-timeline-cursor-chip.png`、`studio-host-adaptive-*.png` 已按新 UI 重拍；app 102 项 lib 测试 + 17/2/5/2 集成测试全绿。

> **v1.4 UI 重做（2026-12-20）**：把编辑器/展馆内层从平面 `rect/outline` 全面换为 `lssmj-ui` 新圆角图元（胶囊按钮/滑块/圆旋钮/开关/圆角卡片/软阴影，逐三角形裁剪 + 1px 羽化），宿主新增真实极光背板经 `SceneWgpuBackend::set_backdrop_images` 进入玻璃模糊/折射链，`glass.wgsl` 改用解析圆角盒法线并修正 NaN/反向 smoothstep，颜色按线性空间重新校准（选中态为深蓝玻璃而非粉蓝）；展馆、时间线、曲线编辑器、右键菜单与嵌入视口圆角同步升级；720×520 窄窗采用最小控件/字体高度、省略号、紧凑角色卡与全宽材质样例卡，修复 4 轨时最后一行越出面板。LSSMJ 既有仓提交 `598da41`（`lssmj-ui` 117 项、`lssmj-scene-wgpu` 71 项 CPU + GPU glass smoke，clippy 全绿），引擎 pin `273bbb1`；app 197 项测试 + `scripts/check.ps1` 通过，宿主 120 帧 `submitted=120 failures=0`（含 PID 的 `final_hash` 随运行变化，如 `2014dd21fe414a07` / `b0c9a9e6098ef1c7`）、游戏 `final_hash=db52ee687584f30b`；主要截图见 `studio-host-editor.png`、`studio-host-exhibit-*.png`、`studio-host-adaptive-*.png`、`studio-host-video-timeline.png` 等。


---

## 0. 结论先行

我们不做“换一套贴图颜色的 HUD”，而是新增三层能力：

1. **Glass 渲染与动效层**：在 LSSMJ 现有 3D + 后处理 + UI 覆盖层之间，加入可拆解的 Liquid Glass 效果栈（背景采样、模糊金字塔、折射/色散、边缘高光、阴影、噪点/抖动、圆角 SDF、弹簧动效、可访问性降级）。旧 `UiCanvas`/`Theme` 控件与文字/IME/滚动能力保留并复用。
2. **Studio（展览 + 工坊 + 编辑器）**：默认“新手模式”只暴露 6 个主旋钮 + 预设卡 + 一键修复；进阶模式逐层拆开所有特效/状态/动作/贴图。核心是“展览馆”：图标馆、玻璃材质馆、组件馆、动作馆、模型/贴图/音频馆、展览编排板。
3. **AI 契约**：所有 UI/特效/动作/展品状态统一为版本化 JSON + 稳定 ID + 类型化操作（dry-run / validate / undo / audit）。窗口内 UI、命令行 `trit-gui`、MCP 工具、热重载文件共享同一套状态和同一套校验器。

**第一刀推荐**：Phase 0（契约+黑底舞台+基础 Glass 着色器原型）→ Phase 1（Glass 核心渲染接入暂停菜单/HUD）→ Phase 2（Studio 新手模式 + 效果拆分检查器 + 预设/撤销/热重载）。先让“摸起来像”成立，再铺满展品与 AI 接口。

---

## 1. Apple 26 参考边界（参考什么、不参考什么）

### 1.1 必须参考的“气质与工程标准”

- **材质逻辑**：半透明玻璃本体 + 背景模糊/提亮/增饱和 + 边缘折射/倒角 + 细而亮的高光边 + 克制阴影；内容与材质分离，玻璃只做容器/层级，不遮挡文字可读性。
- **层级与克制**：少量浮起表面、清晰的主次与焦点；默认纯黑舞台（`#000000`）让玻璃边缘和反射成立；不把每个像素都做成玻璃。
- **动效**：弹簧驱动、可中断、可跟手、按压缩放、容器展开/形变、进入 stagger；状态切换连贯而非线性生硬；支持 reduced-motion 降级。
- **可访问性**：动态字体、足够点击区（建议最小 44×44 逻辑像素）、高对比模式、降低透明度模式、焦点环、键盘/IME 完整可用。
- **控制台与展陈工艺**：图标统一网格/光学居中/线宽一致；展品网格、大图预览、细节参数、A/B 对比、状态矩阵。

### 1.2 明确不参考/不复制

- 不复制 Apple 的 SF Symbols、SF 字体、系统图标、壁纸、Control Center/设置界面截图、Logo、商标或任何专有素材。
- 不绑定 Apple 平台 API；自研/使用开源字体（现有 `NotoSansSC-VF.ttf`，可增加开源无衬线拉丁字体）与自有矢量图标集。
- 不照搬“全屏都磨砂”的效果；不为了玻璃牺牲文本对比度、性能或旧模式可用性。

### 1.3 黑色舞台规范

- 默认清屏：`[0.0, 0.0, 0.0, 1.0]`（OLED 纯黑）；Glass 面板背景采样自该黑色舞台 + 场景内容 + 更低层玻璃。
- 舞台背景可选：`Pure Black`（默认）/ `Graphite`（极暗径向渐变）/ `Warm Black`；展品预览可按展品覆盖，但默认回归纯黑。
- 黑色舞台上不允许大面灰色填充；层次靠玻璃本体、rim、阴影和内容对比建立。

---

## 2. 总体架构与现有代码落点

### 2.1 现有管线（已核对）

- `lssmj-ui`：即时模式 `UiCanvas` 输出平面矩形 `UiVertex` 和字形 `GlyphVertex`；`Ui` 提供焦点/输入/IME/滚动/富文本/Unicode 字体；`Theme` 只有颜色/scale/padding/gap；**没有圆角、模糊、反射、动画**。
- `lssmj-scene-wgpu`：`SceneWgpuBackend::set_ui(&UiCanvas)` 拷贝 HUD 顶点；`submit` 依次做 3D/后处理，再把 HUD 平面层与 glyph 层直接画到 swapchain；**当前 UI 不采样场景背景**。
- `50-app/trit-window`：`main.rs` 中 `draw_ui`/`draw_pause_menu` 直接使用 `UiCanvas` + `Ui` + `Theme::DARK`；`draw_ui` 写 HUD，`draw_pause_menu` 写控件；已有 offline/online 两套模式、cooked 资产、网络、音频逻辑与 123 项测试。

### 2.2 新增分层

```text
数据/契约层      lssmj-glass (纯 CPU, 无 wgpu/unsafe)
                 tokens / presets / effect stack / style resolver / motion engine
                 / icon defs / exhibit schema / validation / diff / contrast audit
       │
布局与输入层      lssmj-ui (保留现有 Ui/UiCanvas/焦点/IME/滚动/Unicode/富文本)
                 + GlassCanvas 输出（与文字/控件共享 rect/state/id）
       │
渲染层           lssmj-scene-wgpu 新增 glass pass（glass.wgsl + blur pyramid + SDF/折射/rim）
                 SceneWgpuBackend::set_glass_ui(&GlassCanvas)
                 保留旧 set_ui 路径作为降级/兼容
       │
应用层           50-app: src/studio/* + glass_ui.rs + ai_bridge.rs + bin/trit-gui
                 assets/ui/{tokens,presets,icons,exhibits,...}
```

### 2.3 落点约定

- **`D:/KF/LSSMJ-window/crates/lssmj-glass`（新 crate）**：纯数据/算法/校验/动效/预设/展览 schema；`#![forbid(unsafe_code)]`、单元测试密集，可被引擎 CI/WASM/CLI 复用（不依赖 wgpu）。
- **`D:/KF/LSSMJ-window/crates/lssmj-scene-wgpu`（扩展）**：新增 `glass` 渲染模块（着色器、离屏目标、模糊链、面板绘制、状态管理），实现 `SceneWgpuBackend::set_glass_ui` / `clear_glass_ui`；`submit` 内先渲染场景+后处理，再做 backdrop capture、玻璃表面合成，最后现有 glyph/flat 文本层；保持原 `set_ui` 与旧测试不变。
- **`50-app/trit-window`**：
  - `src/studio/mod.rs`：Studio 模式状态机与帧循环；
  - `src/studio/tokens.rs`：token/预设读写、热重载、diff/undo；
  - `src/studio/exhibit.rs`：展品目录/筛选/预览配置/编排；
  - `src/studio/inspector.rs`：新手/进阶检查器、状态矩阵、效果栈 UI；
  - `src/studio/motion_editor.rs`：曲线/弹簧编辑器与时间线；
  - `src/studio/icon_lab.rs`、`asset_lab.rs`：图标/模型/贴图/音频展品编辑；
  - `src/studio/bridge.rs`：本地 AI 协议（命令总线、JSON-RPC/MCP 适配、截图/像素探针）；
  - `src/glass_ui.rs`：GlassCanvas 与现有 `Ui`/`draw_ui`/`draw_pause_menu` 的桥接，旧离线/联机 HUD 逐步换肤。
- **资产**：`assets/ui/tokens/default.glass.json`、`assets/ui/presets/*.glass.json`、`assets/ui/icons/*.tricon.json`、`assets/ui/exhibits/catalog.json`、`assets/ui/textures/*`、`assets/ui/generated/*`（缩略图/运行缓存，打包时排除或重建）。UI 纹理复用现有 cook/GUID/refcount 链路或独立 `ui.project`（见 §7）。
- **二进制**：`trit-gui`（headless CLI / `--mcp` MCP stdio server / `validate` / `apply` / `exhibit`），与窗口 Studio 共享 `lssmj-glass` 与 bridge 协议。

---

## 3. Liquid Glass 效果系统（拆到独立层）

### 3.1 数据模型

每个玻璃表面（HUD 条、面板、按钮、卡片、滑块、弹窗、展品卡）不再只有一组矩形，而是一个 `GlassSurface`：

```json
{
  "id": "pause.panel",
  "role": "panel",
  "bounds": "layout:auto",
  "preset": "glass.obsidian",
  "state": "default",
  "overrides": { "effect.blur.radius_px": 32 },
  "effects": [
    { "id": "backdrop.blur", "kind": "backdrop_blur", "enabled": true, "params": { "algorithm": "dual_kawase", "radius_px": 32, "quality": 3, "saturation": 0.25, "brightness": 0.02 } },
    { "id": "lens.refraction", "kind": "lens", "enabled": true, "params": { "bevel_px": 10, "thickness": 0.65, "ior": 1.33, "dispersion_px": 0.6, "falloff": 1.6 } },
    { "id": "body.tint", "kind": "body", "enabled": true, "params": { "color": [1,1,1,0.08], "blend": "normal", "luminance_adapt": 0.25 } },
    { "id": "rim.specular", "kind": "rim", "enabled": true, "params": { "width_px": 1.0, "intensity": 0.85, "light_deg": 135, "sharpness": 0.7, "pointer_reactive": 0.4 } },
    { "id": "shadow.elevation", "kind": "shadow", "enabled": true, "params": { "ambient": 0.35, "key": 0.5, "blur_px": 28, "offset_y_px": 10, "spread_px": 2 } },
    { "id": "surface.noise", "kind": "surface_detail", "enabled": true, "params": { "grain": 0.018, "dither": 0.5 } }
  ]
}
```

规则：

- 效果按 `id` 稳定寻址；`enabled`、参数、顺序、状态覆盖均可单独修改；预设可继承（`extends`）。
- 每个效果可选 `quality_fallback`（低配时关闭/降级）与 `reduce_transparency` 替代值。
- 每个组件支持状态矩阵 `default / hover / pressed / focus / disabled / loading / error / selected`，状态可覆盖任意效果参数或整条 motion。
- “特效拆分”在 UI 与 AI 协议中是同一结构：不做黑盒总强度，每个层有独立开关、滑块、数值、曲线和 GPU 成本估算。

### 3.2 效果层清单与参数（可独立控制）

| 层 | 关键参数 | 默认（Obsidian） | 说明 / 性能 |
| --- | --- | --- | --- |
| `backdrop.capture` 背景采样 | `source`（scene/black/lower_glass）、`layer`（0..2） | scene/black | 最多 3 层玻璃栈，超出合并到同一背景源 |
| `backdrop.blur` 模糊 | `algorithm`（gaussian_separable / dual_kawase）、`radius_px` 0..64、`quality` 1..4、`downsample` | dual_kawase, 32px, q3 | 先建共享降采样链；Gaussian 仅高画质单面板启用 |
| `backdrop.color` 背景调色 | `saturation` -1..1、`brightness` -1..1、`contrast` -1..1、`exposure` | +sat 0.25 | 在模糊采样后做颜色矩阵 |
| `lens` 折射/倒角 | `bevel_px` 0..24、`thickness` 0..1、`ior` 1..2、`dispersion_px` 0..4、`falloff`、`normal_source` | bevel 10 / thickness .65 / dispersion .6 | 用圆角 SDF 法线扰动模糊采样；低配关闭 dispersion |
| `body` 玻璃本体 | `color` RGBA、`alpha` 0.02..0.35、`gradient`（none/linear/radial）、`blend`、`luminance_adapt`、`frost_opacity` | 白 8% | tint 可以自适应背景亮度，保证黑底与亮场景都可读 |
| `rim` 边缘/高光 | `width_px` 0.25..4、`color`、`light_deg`、`intensity` 0..2、`sharpness`、`inner_glow`、`pointer_reactive` | 1px / 白 / .85 / 135° | 可跟随指针产生轻微高光移动；可单独关闭 |
| `specular` 顶线/扫光 | `top_line`、`sweep_strength`、`sweep_speed`、`sweep_width` | top .4 / sweep 0 | 展品/主按钮可启用扫光 |
| `shadow` 深度/投影 | `ambient`、`key`、`offset_x/y_px`、`blur_px` 0..64、`spread_px`、`inner_shadow`、`elevation` 0..5 | blur 28 / offset y 10 | 先画阴影再画玻璃；elevation 映射到 token，不直接写死 |
| `surface_detail` 表面 | `grain` 0..0.06、`grain_scale`、`dither`、`texture`（asset GUID/内置 noise/gradient）、`uv_scale`、`texture_blend` | grain .018, dither .5 | 防色带、增质感；纹理完全独立可换 |
| `geometry` 几何 | `corner_radius` 0..48、`squircle` 0..1、`border_px`、`inner_padding`、`shape`（rect/circle/capsule） | radius 24 / squircle .4 | 连续圆角（squircle）算法在 SDF 内实现 |
| `content_protection` 文本保护 | `scrim_opacity` 0..0.3、`under_text_only` | 0.08 | 亮背景/玻璃上保证文字对比度；可做无障碍自动修复 |

全局/系统级覆盖：

- `reduce_transparency`：关闭 blur/lens/specular 扫光，玻璃变不透明深色实底 + 实边；布局不变。
- `reduce_motion`：spring 全部替换为 0ms/淡入淡出，禁用循环/扫光。
- `increase_contrast`：rim 增强、文字纯白/纯黑、背景 scrim 提升、禁用低对比 tint。
- 质量档 `Low / Medium / High / Ultra`：由 Studio 顶部一键切换，也可 `auto`（按帧时间动态降级）。

### 3.3 重叠与背景来源规则

- 默认所有玻璃表面共享同一张背景源（场景/黑底）：性能最好，视觉统一。
- 进阶 `layer` 支持：
  - `scene`：场景 + 后处理后的画面（不含 HUD）；
  - `ui.layer0`：已合成的最底层玻璃+内容（用于弹窗/抽屉叠在面板上）；
  - `ui.layer1`：最多第二层；
  - `black`：展品舞台专用。
- 渲染顺序固定：背景舞台/场景 → 阴影 → layer0 玻璃 → layer0 内容 → layer1 玻璃（采样 layer0 合成结果）→ layer1 内容 → glyph/文本。层数上限可配置，默认 2，最多 3。

### 3.4 文字、图标与图像

- **文字**：继续使用现有 Unicode `FontFace`/`FontFamily` + glyph atlas（保留中文 IME/选区/富文本/换行）；玻璃只作为背景/容器。新增 `TypeToken`（字号阶梯、字重、行高、字距、动态缩放）；文本对比度自动诊断（见 §7）。
- **图标**：建立自有矢量图标格式 `.tricon.json`（24×24 网格，path/line/circle/rect 命令 + stroke/fill/round/corner/join），不使用 SF Symbols。图标在 GPU 上走 SDF/抗锯齿填充或按尺寸烘到 R8/SDF 图集；参数可调线宽/圆角/填充/光学对齐；支持导入 SVG（仅受支持子集、严格校验）。
- **贴图**：程序化 noise/gradient 与导入 PNG/SVG 都走同一 `TextureLayer` 参数；导入资源必须通过 cook/尺寸/格式校验并记录 GUID；热重载生效。
- **模型/GLB 展品**：复用 LSSMJ 模型/GPU 蒙皮/动画采样；展台可旋转、缩放、切 clip、调时间缩放、改材质覆盖。

### 3.5 动效系统（Motion）

- 动效 token：`quick`（~140ms）、`standard`（~240ms）、`emphasized`（~420ms）及弹簧 `response`/`damping_fraction`/`bounce`/`initial_velocity`；全部可自定义。
- 独立动效条目（按状态/事件绑定，不写死）：
  - `enter` / `exit`：透明度、位移、缩放、blur 半径、rim 强度；
  - `hover` / `press`：缩放 0.96..1.04、亮度、rim 位移、高光跟随；
  - `focus` / `selected`：形态/边框/发光；
  - `morph`：面板↔弹窗、图标↔按钮、dock 放大（弹簧可中断）；
  - `stagger`：列表/展品网格进入延迟与顺序；
  - `ambient`：克制扫光/呼吸（默认关闭，可由展品或用户显式开启；`reduce_motion` 自动停用）。
- 动效求解与 UI 线程解耦：`lssmj-glass::MotionEngine` 固定子步积分弹簧，支持中断、反向、时间缩放、全局暂停、逐帧/逐时间点捕获（给 AI 和展品时间线）；状态只存值+目标+速度，可序列化，便于快照和 AI 精确操作。
- Studio 的“动作馆”提供：曲线/弹簧编辑器、时间线 scrub、A/B、触发按钮（hover/press/enter/exit/win/lose）、应用到任意组件/状态、导出 `.motion.json`。

---

## 4. Studio：展览 + 工坊 + 低门槛编辑

### 4.1 进入方式与布局

- 入口：`TRIT_WINDOW_MODE=studio`（或独立 bin `trit-studio`，同进程复用窗口/GPU/字体），也可从暂停菜单/命令行进入；不依赖联机，不运行游戏计时。
- 布局（全部使用同一套 Liquid Glass 组件，dogfooding）：
  - 顶栏：模式切换（新手/进阶）、预设选择、撤销/重做、保存、导入/导出、质量档、可访问性开关、搜索/命令面板；
  - 左栏：展品分类（图标/玻璃/组件/动作/模型贴图/音频/展板）+ 搜索/标签/收藏；
  - 中央舞台：纯黑背景 + 展品/组件实时预览；支持单件/网格/对比（A/B、before/after）；
  - 右栏检查器：基本/效果/状态/动作/贴图/AI 标签页；
  - 底部：动作时间线/波形/状态触发按钮（可折叠，默认收起保持极简）。
- 键盘：`Esc` 返回/退出，`Ctrl+K` 命令面板，`Ctrl+Z/Y` 撤销重做，`Tab` 焦点导航，`F1` 上下文帮助；所有可点击区域最小 44×44 逻辑像素。

### 4.2 新手模式（默认，门槛最低）

- 顶部 6 个主旋钮（每个都有实时预览、数值、重置、说明气泡）：
  1. **Glass**：整体玻璃通透/存在感（映射 body alpha + rim）；
  2. **Blur**：背景模糊半径与质量（自动推荐，不暴露算法）；
  3. **Corner**：连续圆角大小；
  4. **Tint**：主色调/冷暖（从预设色板选择或取色）；
  5. **Depth**：阴影/层级；
  6. **Motion**：弹性和速度（选“稳重/轻快/弹性”三档 + 强度）。
- 一键操作：预设卡（Obsidian / Clear / Frost / Ice / Aurora / High Contrast）、**自动可读性修复**（对当前背景计算对比度并提升 scrim/文字色）、**重置全部**、**撤销**、**锁定**防误触、**导出预设**。
- 新手保护：隐藏 shader/算法/层栈术语；任何改动实时预览；危险操作二次确认；内置 60 秒导览（“这是什么→拖一下看变化→恢复”）；所有面板中英文对照。
- 进阶入口显眼但不打扰：右上“进阶”开关切到完整效果栈与状态矩阵。

### 4.3 进阶模式（精细控制）

- **效果栈检查器**：每层独立 enable/solo/bypass、拖拽排序、复制/粘贴层、参数分组（滑块+数值输入+曲线/渐变编辑）、GPU 成本估算、状态覆盖编辑、动画绑定；每层可单独恢复默认。
- **状态矩阵**：一键切换 default/hover/pressed/focus/disabled/loading/error/selected 并在舞台真实触发；支持复制状态、只对当前状态覆盖某个参数。
- **对比**：当前 vs 预设/原版分屏、差异列表（仅显示被改参数）、导出 diff。
- **热重载**：保存 `.glass.json` → 窗口自动重载（校验失败保留旧版并显示精确错误位置）。

### 4.4 展览馆（所有美术素材）

展品目录由 `assets/ui/exhibits/catalog.json` 驱动，也支持扫描发现与手工策展；每件展品：

```json
{
  "id": "icon.crystal",
  "kind": "icon",
  "name": { "zh": "晶体", "en": "Crystal" },
  "tags": ["game", "collectible", "crystal"],
  "source": "icons/crystal.tricon.json",
  "preview": { "stage": "glass_tile", "states": ["default", "hover", "selected"], "size": 96 },
  "ai": { "description": "六边形切面晶体图标，适合拾取/收集物。", "intents": ["hud", "inventory", "collect"] },
  "license": "project-original",
  "featured": true
}
```

分类与可编辑项：

1. **图标馆**：自有 `.tricon` 图标网格（按类别/标签筛选、多尺寸玻璃砖预览、搜索）；单击进入 Icon Lab：线宽、圆角、填充/描边、光学居中、双色/玻璃着色、悬停/按下动效、SVG 导入/导出、复制变体；支持把图标绑定到 HUD/按钮/展品卡。
2. **玻璃材质馆**：所有 Glass 预设实时渲染在黑色舞台/示例场景/示例组件上；可克隆、重命名、继承、设默认、对比；显示每层效果与成本。
3. **组件馆**：按钮、分段控件、开关、滑条、输入框、下拉/选择器、卡片、列表、HUD 条、弹窗、Sheet、Toast、Tooltip、Dock；显示组件状态矩阵与全部效果参数，可“应用当前预设到本组件”。
4. **动作馆**：弹簧/曲线预设与组合动效（按钮弹性、卡片展开、弹窗进场、Dock 放大、图标脉冲、列表 stagger、扫光）；带舞台示例、时间线 scrub、曲线/弹簧编辑器、速度/弹性实时调、A/B、触发状态、导出/应用。
5. **模型/贴图/材质馆**：枚举所有 GLB/静态/蒙皮模型、动画 clip、PBR 材质、纹理（含现有 cooked 资产与 UI 贴图）；黑底展台旋转/缩放/切 clip/时间倍率、材质 override、纹理参数；显示 GUID/来源/依赖/标签/AI 描述。
6. **音频馆（无设备）**：展示所有合成/导入 clip 波形、时长、循环点、优先级、空间参数；可试听逻辑上的事件触发（只更新统计与波形，不开真实音频设备；若未来解除限制再接设备）。
7. **展览编排板（Exhibit Board）**：以卡片/整屏编排展品集：标题、说明、标签、精选/排序/隐藏、背景舞台、对比项、展示模式（全屏演示/导览）；支持一键“策展预览”和导出静态展品清单。
8. **可扩展性**：新增资产放入约定目录并登记/自动扫描后即出现在对应馆；导入失败给出可操作错误；所有展品与参数都可在 Studio 中修改并写回 JSON。

### 4.5 低门槛流程示例

- 新用户：打开 Studio → 默认黑底 + 一个 Obsidian 玻璃面板 + 6 个主旋钮 + 3 个示例预设 → 拖 Blur/Glass/Motion → 点“教程/说明” → 满意后“应用到游戏 HUD/暂停菜单”或“保存为新预设”。全程不需要知道 shader、文件名或 JSON。
- 美术/TA：进入进阶 → 拆开 Blur/Rim/Shadow/Motion 层 → 为按钮状态绑定 spring → 在动作馆调曲线 → 应用到组件 → 存预设 → 导出 diff 给同事/AI。
- AI：读取组件/效果描述 → dry-run 修改若干参数 → 读对比度/布局诊断与截图 → apply → 保存新预设并在展览馆生成展品卡。

---

## 5. 给 AI 用的契约（核心设计）

### 5.1 原则

- **一处状态**：`StudioState`（tokens/presets/exhibits/selection/preview/playback）是唯一事实源；窗口 UI、CLI、MCP、文件编辑都通过同一 `StudioCommand` 校验和应用。
- **稳定 ID**：所有对象有语义稳定 ID（`glass.panel`、`control.button.primary`、`effect.blur`、`motion.spring.snappy`、`icon.crystal`、`exhibit.icons`），不依赖屏幕坐标或数组下标。
- **类型化操作 + dry-run**：AI 不能直接改 shader 源码；只能提交版本化操作列表；先返回 diff、受影响对象、诊断与预估 GPU 成本；确认后原子应用。
- **可观测**：提供截图（可指定帧/时间/区域）、像素探针、对比度审计、布局框、GPU 成本、历史/版本号；多模态模型能“看→改→验证”。
- **可回滚**：每条操作进入 history；破坏性操作前自动快照；文件写回原子化；保留最近 N 个预设版本。
- **本地安全**：仅绑定 `127.0.0.1`/本地命名管道；随机会话 token；操作白名单；资源路径限制在允许根目录；尺寸/数量限制；不存在任意代码执行、任意文件读写、网络外连。

### 5.2 文件与 schema

- `docs/gui/AI_CONTRACT.md`（人类+AI 可读，含工作流、示例、禁止事项）
- `docs/gui/schema/trit-glass-1.schema.json`（preset/tokens/effect）
- `docs/gui/schema/trit-motion-1.schema.json`
- `docs/gui/schema/trit-exhibit-1.schema.json`
- `docs/gui/schema/trit-studio-ops-1.schema.json`（请求/响应/diff/诊断）
- 由 `lssmj-glass` 的 Rust 类型 + schema 一致性测试保证：每个字段有类型、单位、范围、默认值、可读描述；schema 演进入侵通过 `schema_version` 与迁移器处理。

### 5.3 操作协议（草案）

请求：

```json
{
  "protocol": "trit-studio-ops/1",
  "revision": 42,
  "dry_run": true,
  "ops": [
    { "op": "effect.set", "target": "glass.panel", "effect": "backdrop.blur", "param": "radius_px", "value": 36 },
    { "op": "effect.set", "target": "glass.panel", "effect": "rim.specular", "param": "pointer_reactive", "value": 0.6 },
    { "op": "motion.set", "target": "control.button.primary", "state": "press", "preset": "motion.spring.snappy" }
  ]
}
```

响应：

```json
{
  "ok": true,
  "revision": 43,
  "applied": 3,
  "diff": [{ "path": "presets.glass.obsidian.effects.backdrop.blur.radius_px", "before": 32, "after": 36 }],
  "diagnostics": {
    "contrast": [{ "target": "pause.panel", "ratio": 7.2, "level": "AA", "ok": true }],
    "performance": { "estimated_passes": 5, "quality": "high", "within_budget": true },
    "errors": []
  },
  "snapshot": "history/0042"
}
```

操作列表（首版）：

- 只读：`state.get`、`tokens.list/get`、`preset.list/get`、`component.describe`、`effect.describe`、`exhibit.list/get`、`motion.list/get`、`diagnostics.contrast`、`diagnostics.layout`、`diagnostics.performance`、`history.list`、`view.capture { rect?, time_ms?, state?, format }`、`view.probe_pixel { x, y, time_ms? }`、`validate`。
- 写入：`ops.apply`（含 `dry_run`、`expected_revision`、原子事务）、`token.set`、`effect.set/toggle/reorder/add/remove`、`component.bindPreset`、`component.setStateOverride`、`motion.set`、`exhibit.select/update/reorder`、`preview.setState`、`asset.import`（受限类型/路径）、`preset.save/clone/delete/apply`、`exhibit.save`、`history.undo/redo`、`snapshot.save/restore`、`view.setStage`（pure_black/graphite）。
- 批量与回滚：一次 `ops.apply` 要么全成功，要么全不写；`expected_revision` 防止并发覆盖；冲突返回 `stale_revision` 与新状态。
- 禁止：任意 JSON Patch 写任意文件、上传 GLSL/WGSL、读取系统路径、执行命令、修改网络/存档等其他状态；`asset.import` 只接受白名单扩展名、大小上限、根目录内相对路径，经严格 importer 校验后生成新 GUID/条目。

### 5.4 接入形态

- **窗口内 bridge**：Studio 主循环每帧开始处理来自 `StudioBridge` 的请求队列；AI 修改在帧边界原子应用，下一帧反映到 UI/GPU；响应带 `revision`。传输：本地 TCP JSON-RPC（127.0.0.1 随机端口写入 `<data_dir>/studio_bridge.json` 含端口+token）或 Windows 命名管道；只支持单写者。
- **CLI `trit-gui`**（headless/离线，适合 CI 和脚本）：
  - `trit-gui validate <preset/exhibit>`
  - `trit-gui apply --preset X --ops ops.json [--dry-run] [--out ...]`
  - `trit-gui exhibit list/export`
  - `trit-gui schema export`（如需要）
  - 运行中传入 `--live` 自动发现 `studio_bridge.json` 转发；
  - 无窗口时对 CPU 可验证的部分（schema、diff、对比度估算、动效曲线/时间采样）全部可跑；截图仅在 live Studio 或离屏 GPU 模式下提供。
- **MCP server**：`trit-gui --mcp` 通过 stdio 暴露工具资源提示：
  - tools：`glass_get_state`、`glass_describe_component`、`glass_describe_effect`、`glass_list_exhibits`、`glass_list_presets`、`glass_apply_ops`（必带 dry_run 参数可默认 true）、`glass_capture_view`、`glass_probe_pixel`、`glass_audit_accessibility`、`glass_undo/redo`、`glass_save_preset`；
  - resources：`glass://presets/*`、`glass://exhibits/*`、`glass://schema/*`、`glass://state`；
  - prompts：`restyle-component`、`build-glass-preset`、`curate-exhibit`、`import-icon-batch`（示例化工作流）。
  - MCP server 与 CLI 共用同一 `StudioCommand` 实现；未连接窗口时工作在 headless 文件模式，连接后转发到 live Studio。
- **AI 文档与元数据**：
  - 每个组件/效果/预设/展品/图标带中英名称、`description`、`tags`、`intents`、unit/range、示例和“不要这样做”；
  - `docs/gui/AI_CONTRACT.md` 提供 10+ 真实工作流与错误恢复示例；
  - 所有示例在 CI 中作为 schema/操作测试运行，防止文档漂移。

### 5.5 AI 典型工作流

1. **改一个组件**：`component.describe(control.button.primary)` → `effect.describe` → `ops.apply(dry_run=true)` 改 blur/rim/press spring → 查看 diff/contrast/perf → `ops.apply(dry_run=false)` → `view.capture(state="hover")` 验证 → `preset.save`。
2. **做一整套主题**：读当前 tokens → 克隆预设 → 批量设置语义 token → 对 6 个组件绑定 → 审计所有状态对比度与性能预算 → 生成展览卡。
3. **批量导入图标**：`asset.import` 提交 SVG 列表（dry-run 校验）→ 自动生成 `.tricon` 与展品元数据草稿 → 人工/`ops.apply` 调线宽与标签 → 写入 catalog。
4. **调动作**：`motion.set` 改响应/阻尼 → `view.capture(time_ms=...)` 多帧对比 → 确认无 reduced-motion 违规（必须提供 0ms 替代）。
5. **违规恢复**：任何 `ok:false` 带 `errors[{path, code, message, hint}]`，AI 可精确修复；`history.undo` 可回滚到 revision。

---

## 6. 渲染技术方案与性能

### 6.1 `lssmj-glass`（CPU）

- 无 wgpu/平台依赖；`#![forbid(unsafe_code)]`；仅标准库 + 可选 serde（仅 LSSMJ 侧新增依赖需评审/缓存/锁定版本）。
- 结构：`Id`、`Unit`、`Range`、`Color`、`DesignTokens`、`GlassPreset`、`EffectLayer`（tagged enum，每种参数强类型+validate）、`StateOverrides`、`MotionPreset`（spring/curve）、`Timeline`、`IconDef`、`ExhibitCatalog`、`StudioOp/StudioResponse`、`Diagnostics`。
- 解析与布局：把 preset/state/token 解析成每个 `GlassSurface` 的有效参数（继承、覆盖、reduce_transparency/motion、quality 降级）；输出渲染无关 `GlassDrawList`，便于 CPU 测试与 headless 诊断。
- 动效：固定子步弹簧积分（半隐式欧拉 + 可选中点），支持中断、目标变化、delay、stagger、速度；`step_ns(dt)` 确定性，便于回放/截图/AI 时间采样。
- 诊断：静态对比度估算（WCAG 相对亮度），对已知 scrim/tint 与可配置背景采样（Studio 可传背景平均色或像素探针）；布局溢出/触摸目标尺寸检查；动效 duration=0 的 reduced-motion 检查；参数范围与 GPU 成本估算。
- 文本/JSON：规范序列化（键排序、LF、数值格式固定），写回 preimage 保留、diff 稳定；schema 版本 `trit-glass/1`。

### 6.2 GPU（`lssmj-scene-wgpu`）

- 扩展 `SceneWgpuBackend`：
  - 新字段 `glass: Option<GlassFrame>`、`glass_targets: GlassTargets`（backdrop 纹理、2–3 层、mip 链、尺寸=surface 物理像素），`glass_pipeline`、`glass_bind_layout`、`glass_shader`。
  - 新 API：`set_glass_ui(&GlassCanvas)` / `clear_glass_ui()` / `glass_quality(Quality)` / `glass_accessibility(A11yOverrides)`；旧 `set_ui` 保留，作为 low/fallback。
- `submit` 顺序（不破坏原场景/后处理/UI 路径）：
  1. 3D 主场景 → HDR → 现有后处理（bloom/exposure/ACES 等）得到 LDR 场景结果（Studio 时场景可以是纯黑清屏 + 0 几何）；
  2. 若有 glass：捕获 backdrop（含黑舞台或场景）到 layer0 背景纹理；
  3. 构建共享 blur pyramid（先 1/2、1/4、1/8、1/16 降采样 + 模糊；dual Kawase 每级双 pass，Gaussian 仅在指定高质量/单面板时使用）；
  4. 按厚度/阴影/玻璃表面/内容顺序绘制：阴影 pass（SDF 外扩模糊近似/预生成阴影纹理）→ 玻璃 SDF 面板 shader（采样模糊链 + 折射色散 + 调色/tint + rim/specular + texture/noise + dither）→ 如 layer1 启用，把当前合成结果复制/采样为下层背景再画下一层；
  5. 现有 `UiVertex`/glyph pass 画在玻璃之上（文字保持像素清晰；图标 SDF/图集同理）；
  6. present。
- 着色器要点（`glass.wgsl`）：
  - 圆角矩形 SDF + squircle 连续圆角；四角半径/胶囊/圆形统一 SDF；
  - 边缘法线 = 解析梯度；折射偏移 = 模糊背景按法线偏移，支持 RGB 三通道不同偏移实现轻微色散；
  - 阴影：基于 SDF 的软边 + 偏移/扩散，或低成本屏幕空间模糊阴影；优先用解析近似保证性能；
  - 噪声用屏幕空间 hash/tiled 纹理，dither 在最终合成避免 8bit 色带；
  - 所有效果参数由 uniform/实例数据传入；不编译多套 shader 分支（或少量 quality variant）。
- 质量与预算：
  - 共享 blur 金字塔是性能关键；面板数量多时只做一次背景金字塔；layer1/2 各自一张共享捕获；
  - `Low`：关闭折射/色散/扫光/低 mip；`High`：完整效果；`Ultra`：Gaussian 可选、更多 mip；
  - Studio 显示每效果预估成本与实际帧 ms；自动降级阈值（如持续低于目标帧率提升一档）；无分配/少分配 per-frame（缓存 bind group/纹理按 size 复用）。
- 兼容与降级：
  - `reduce_transparency` 或 GPU 能力不足：走纯色/渐变不透明面板 + 边框，保留布局与文字；
  - 现有离线/联机 HUD、旧 World 模式、headless 测试不依赖新 pass 时保持旧路径；
  - 不影响现有 `lssmj-scene-wgpu` 66 项测试与像素 hash/golden（新路径显式启用后才有新 hash；旧路径输出不变）。

### 6.3 与现有 UI 的接线

- 新增 `GlassUi`/`GlassCanvas`：包装 `Ui` 的输入/焦点/布局/滚动/字体现有能力，在控件绘制时同时记录 `GlassSurface`（id、rect、role、state、preset）与内容；或者给 `Ui` 增加可选 `glass: Option<&mut GlassCanvas>` 绘制后端。推荐前者薄封装，避免破坏 `lssmj-ui` 现有 API/测试。
- 现有 `draw_ui`/`draw_pause_menu` 渐进迁移：先让暂停菜单、HUD 条、按钮、滑条、输入框使用 Glass 样式；保留 `UiCanvas` 文字/富文本/IME/滚动代码不变；旧平面样式保留给 fallback/World 模式。
- Studio 自身全部用 `GlassUi` 构建，边开发边验证控件与展览界面；游戏内 HUD 使用 Studio 可保存的 preset/token，实时热重载。

---

## 7. 资产与数据格式

- 目录：
  - `assets/ui/tokens/default.glass.json`（语义 token、颜色/间距/字体/圆角/动效/质量/可访问性默认）
  - `assets/ui/presets/*.glass.json`（内建 6 个预设 + 用户保存）
  - `assets/ui/motion/*.motion.json`
  - `assets/ui/icons/*.tricon.json` + 可选 `assets/ui/icons/source/*.svg`
  - `assets/ui/exhibits/catalog.json`（展品编排）
  - `assets/ui/textures/*`（UI 专用贴图，可进 cook 或直接严格解码）
- 一致性：
  - 所有 JSON 带 `format` + `version`，严格解析、未知字段拒绝或显式扩展位；规范化写回（排序、LF、UTF-8 无 BOM）。
  - 资产引用沿用现有 GUID/`CookedAssetRuntime` 引用计数思路：展品/贴图/模型用 GUID 或资产路径白名单，热重载先完整校验再原子切换；坏文件保留旧状态并显示错误。
  - 图标与动作文件是项目原创资产；外部导入素材记录来源/许可/哈希；`assets/ui/generated` 可重建（缩略图等），打包脚本排除运行缓存。
- 存档/迁移：`schema_version` 迁移器（v1→v2）；旧的用户自定义预设保留备份；损坏回退并报告。

---

## 8. 分阶段实施与验收

| 阶段 | 内容 | 验收标准 |
| --- | --- | --- |
| **P0 契约与原型** | 新建 `lssmj-glass`；tokens/effect/preset schema；黑底舞台；`GlassCanvas` + 最小 SDF 圆角面板 + blur/tint/rim 原型（静态 2 面板） | CPU 单测（校验/解析/序列化/diff/对比度估算）全绿；窗口可显示黑底上 2 个玻璃面板，旧 120 帧验收不变 |
| **P1 Glass 核心** | backdrop capture + blur 金字塔 + SDF/折射/rim/shadow/noise/dither + 效果栈全部基础层 + 质量/可访问性降级；暂停菜单/HUD 试点换肤 | 旧模式回归全绿；新 GPU smoke 测（面板/模糊/折射/叠层/降级）；60fps 预算测试；开关每个效果可见且可独立调整 |
| **P2 Studio 基础与效果检查器** | Studio 模式/黑底布局；新手 6 旋钮+预设+自动可读性修复+导览；进阶效果栈/状态矩阵/撤销/重做/保存/热重载/diff | 新用户 5 分钟内完成“改一个预设并应用”；所有效果参数 UI 可改；持久化往返一致；损坏文件回退 |
| **P3 展览馆与内容工坊** | 展品目录/搜索/精选；图标馆+Icon Lab；组件馆状态矩阵；动作馆（时间线/曲线/弹簧编辑）；模型/贴图/材质/音频展品；展板编排 | 全部现有资产进入展馆并可预览；图标/动作/组件修改实时可见并可保存；展品编排持久化 |
| **P4 动效与材质深化** | 可中断弹簧编排、指针响应高光、squircle 形变、图标/组件状态过渡、纹理/材质展品参数热重载、A/B 对比、质量自动降级 | 动作可逐帧 scrub 与导出；无 `reduce_motion` 违规；性能档切换始终 ≤预算 |
| **P5 AI 契约与工具** | `trit-gui` CLI；窗口内 JSON-RPC bridge；MCP server（tools/resources/prompts）；`view.capture`/`probe_pixel`/diagnostics；AI 文档/schema/示例；审计/快照/安全限制 | CLI/MCP 可完成 §5.5 工作流；dry-run/原子/冲突/回滚测试；无越权文件/命令操作；示例进入 CI |
| **P6 产品化与验收** | 可访问性审计/性能预算/打包脚本/文档/CI 静态清单/截图；旧功能回归 | `scripts/check.ps1`、perf budget、联机/离线测试全绿；包内资产完整；README/手册更新 |

**建议节奏**：先把 P0+P1 做扎实（决定“像不像”与流畅度），同时冻结 schema；P2 立即做新手模式与效果拆分（决定“门槛”）；P3/P4 扩展展览与动作；P5 在 schema 稳定后接 AI，避免反复破坏契约。

---

## 9. 测试与质量门

- **CPU**：`lssmj-glass` 单测覆盖：所有参数范围/非法值、继承与覆盖解析、reduce_transparency/motion、对比度计算、弹簧积分确定性与中断、stagger/timeline、图标路径解析、预设/展品/操作 JSON 严格解析与规范写回、diff/patch、undo/redo、AI 操作权限/路径遍历/大小限制、schema 示例与文件一致。
- **GPU/LSSMJ**：新增 glass 离屏/像素 smoke（黑底+玻璃面板、遮挡/叠层、模糊半径单调性、折射色散开关、rim 位置、阴影偏移、质量降级、reduce_transparency 不透明、squircle 角、文字在玻璃上清晰）；旧 66 项测试与截图 hash 不回归（旧路径）。
- **应用**：Studio headless 模式测试（固定视口/虚拟时间/无窗口）：布局命中、焦点/IME/滚动、状态切换、预设保存重载、热重载失败回退、展品目录、AI bridge 请求/响应/并发冲突、截图路径/权限；窗口验收新增 Studio 120 帧（黑底、无失败、固定 JSON 状态 hash + 像素采样断言范围）。
- **AI 契约测试**：将 `docs/gui/EXAMPLES.md` 中每个请求实际喂给 CLI/桥接校验；断言响应 schema；断言禁止操作被拒绝且无副作用。
- **性能**：扩展 perf budget 覆盖 Studio/玻璃场景（1080p 目标 ≤ 16.6ms/帧，低配降级路径有预算；blur 层数/面板数压测）；GPU 资源无泄漏（重复 resize/reload）。
- **可访问性**：自动审计所有默认预设与组件状态文字对比度 ≥4.5:1（大字号 3:1）；reduce_transparency/reduce_motion 快照通过；触控尺寸与键盘焦点路径检查。

---

## 10. 风险、边界与不做什么

- **IP/审美**：只参考 Liquid Glass 的材质/动效/层级原则与工艺标准，不复制 Apple 专有素材/字体/图标/界面；使用自有图标与开源字体；避免“过度玻璃”导致廉价感或可读性下降。
- **性能**：背景模糊与折射是 GPU 大户——共享 blur 金字塔、层数上限、质量档/自动降级、per-frame 零分配热路径是硬约束；不为了效果把默认 60fps 拖垮。
- **玻璃叠玻璃**：最多 3 层，超过即合并背景源；文档明确说明层语义，避免不可控成本与视觉脏乱。
- **兼容性**：旧 `UiCanvas`/`Theme`/`SceneDemo`/`World`/离线/联机/存档/回放/热重载/测试全部保留；新渲染路径作为可选能力启用，不改变旧路径输出。
- **可访问性**：高对比/降低透明度/降低动态是内建一等参数，不是后期补丁。
- **AI 安全边界**：不执行任意代码、不上传/外连、不接收任意 shader/脚本；只接受白名单操作与受限资产导入；所有写入有 revision、审计日志、快照与回滚。
- **范围外**：物理求解器、真实音频设备、Apple OS 全量仿制、在线素材市场/云同步、通用节点式 shader 编辑器（首版不开放 shader 图编辑，仅暴露强类型效果参数；未来如需可基于 effect 扩展）。

---

## 11. “新手门槛最低”验收清单

- 默认打开即有完整黑底 Liquid Glass 示例，零配置可看可玩；
- 6 个主旋钮 + 预设卡 + 实时预览即可完成一次“好看”的定制；
- 每个滑块/开关带中文解释、单位、安全范围与一键恢复；
- 自动可读性修复、质量降级、reduce transparency/motion 开关一键可达；
- 任何操作 ≤1 次撤销；破坏性操作自动快照；误操作可“重置全部”；
- 展品馆所有素材无需命令行即可搜索、预览、试穿、微调、保存；
- 进阶用户可从主旋钮无缝展开到完整效果栈/状态/动作/贴图，不丢当前修改。

## 12. “AI 可用”验收清单

- 所有可调项有稳定 ID、schema、单位/范围/默认值/说明，文档示例可执行；
- 窗口内 JSON-RPC 与 `trit-gui` CLI、MCP 三种入口共享同一命令与校验；
- 支持 dry-run diff、revision 冲突、原子 apply、undo/redo、快照；
- AI 能读取诊断与截图/像素探针/动效时间采样，形成“看→改→验”的闭环；
- 禁止/越权/损坏输入有明确错误与零副作用；离线 headless 也能完成 schema/状态/展品校验与预设修改。
