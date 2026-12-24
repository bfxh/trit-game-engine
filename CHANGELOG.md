# 更新日志

## v0.95.0 — 2026-12-25

第 98 轮：雨预设重做（真实感 + 冲击力）+ 天气通道 8 线程行带并行（天气段 26.5–33 ms → 5.5 ms）+ 天气动画动态分辨率（超 30 fps 预算自动收敛，不卡 UI）。

- **性能：天气通道全并行（`editor-app/src/weather_render.rs`）**：`apply_weather` 按 `available_parallelism().clamp(1, 8)` 把 HDR 拆行带，`std::thread::scope` 每线程独立跑「逐像素天气合成 + 全部粒子 / 地面水圈 / 暴风雪条纹」（`blend_band` / `draw_flake_band` / `draw_line_band` 按整帧 y 行带裁剪写入，雪花与暴风雪逻辑保持原样）。release 实拍（790×620 · 电影预设 + 雾 + 体积光 + 光追 + 雨）：性能卡「天气 5.5 ms」（v0.94 单线程暴风雪 26.5 ms、实机雨 33.1 ms），分阶段合计 47.9 ms（光栅 13.3 · 阴影图 4.5 · SSAO 6.0 · 光追 1.8 · 大气雾 4.4 · 天气 5.5 · 体积光 8.3 · 后处理 4.1），HUD 60.4 ms；输出与串行逐字节一致（单测断言同输入两次逐字节相等）。
- **天气动画动态分辨率（`render3d.rs`）**：`SceneRenderer.weather_anim_scale`（默认 1.0）+ 纯函数 `weather_anim_scale_step(cur, ms)`——仅「非晴 + 动画开」时生效，按上一帧实测耗时把 `render_scale` 再乘动画倍率（目标 30 fps ≈ 33 ms；28–37 ms 死区不动，超预算按 `sqrt(33/ms)` 收缩、富余同式回升，单帧变化限幅 0.80–1.05，夹在 0.30–1.0）；倍率变化时让渲染缓存键失效、下一帧按新尺寸重渲（即使天气时间相位没跨格）；关动画立即复位 1.0。实拍雨动画开启动 6.5 s 后自动收敛到 579×455（0.73×）· 31.4 ms，不再以 30 fps 请求去撞 60 ms 的帧、UI 事件循环不再被拖死；HUD「渲染 宽×高」实时显示实际内部尺寸。
- **雨效重做（`weather_render.rs`）**：
  - 雨天天空：`rain_amt = rain_mm_h / 20`、`rain_k = rain_amt / 0.45`（默认雨预设 = 1）；`dark_sky=[0.060, 0.075, 0.105]` 按 `min(0.94·rain_k, 0.96)` 混入天空（雨时直接替换 HDRI 天空，彻底盖掉金色太阳亮斑）；暴雨云底 `boil` 噪声翻涌；几何云量额外乘 `rain_dim = 1 − 0.42·min(rain_k,1.4)·(0.55+0.45·(1−whiteout))`。
  - 湿地面重写：侧壁轻压暗；`dark=[c·0.34, 0.37, 0.43]` × `wet·0.94`；Fresnel `(1−ndv)²`；反射色 `sky_base·1.55 + [0.020, 0.024, 0.032]`；水膜 `(wet·(0.07+0.24·fres)).clamp(0, 0.42)`；积水洼 `smoothstep(0.50, 0.70, noise2(wx·0.13+1.7, wz·0.13−0.9))`，反射量 `0.42+0.30·fres+0.24·ripple`（上限 0.82）；涟漪噪声只在 22 m 内算（防远地面像素级白噪混叠），高光 `ripple·puddle·0.22`。
  - 中景密雨改视锥体积采样（废弃世界立方体 ±30 m，其远边界会在地平线堆出白带）：深度 5–48 m 按 `dm=(dmin³+r4·(dmax³−dmin³))^(1/3)` 均匀撒点，上下边缘 18% 渐隐 + 34–48 m 远淡出；`rain_count=2300·rain_amt`（0.25–1.5 夹紧），拖尾 `0.045+0.020·r5`，冷蓝白 `[0.64+0.16r1, 0.73+0.16r1, 0.88+0.15r1]`；新增不裁剪的 `project_point` 让线段类粒子在屏幕边缘自然进出。
  - 近景雨帘：`near_rain_count=300·rain_amt`，相机视锥 2.4–10 m 按 `2.4+r4²·7.6`，`exposure=0.018+0.006r3`（贴近真实 1/55 s 快门，贴脸雨滴是短斜线不是白棍），冷蓝白 `[0.66+0.12r5, 0.76+0.12r5, 0.92+0.10r5]`、alpha `0.15+0.15r2`，`thick=0.34`，`project_point`；中景雨丝 alpha 由 `0.24+0.28r5` 降到 `0.20+0.24r5`。
  - 地面雨滴涟漪：`splash_count=340·rain_amt`；从屏幕下半屏（行 30%–100%）哈希采样像素，读深度（>0）与法线世界 y 分量（>0.55）反投影重建世界点；世界 XZ 16 边形水圈 `rad_m=(0.035+0.30·ph^0.62)·(0.80+0.40r5)`、周期 `0.40+0.40r3`；`draw_line_band(..., taper=false, thick=-1.0, surface_only=true)` 细线只写主行并要求深度落在真实表面（`cz−450..cz+1400`），不会画到天空 / 悬空；`ph < 0.34` 时在表面再画撞击水花亮点（半径 `0.8–2.2`、alpha `k_a·0.62·flick`）。
  - `draw_line_band` 扩展：`surface_only` / `thick<0` 单行细线 / `thick>0` 向 `ix+1` 加宽 / `taper` 时 `tb=0.40+0.60t`。
- **雨预设（`weather.rs`）**：雾色改 `[0.10, 0.12, 0.155]`（线性 HDR 铅蓝灰）、能见度 `(190/intensity).clamp(70, 520)`（默认 0.75 → 253 m）、`wetness=0.92·intensity`；预设文案改为「雨：气温 13°C → 暖雨；铅灰暴雨云 + 密集斜雨丝 / 近景雨帘 + 积水反光与地面涟漪，迎水面压暗（能见度约 250 m）。」
- **无 HDRI / IBL 时雨天天空被暮色背景盖掉（真实用户配置 bug 修复）**：用户配置 `ibl=false` + `bg=1`（暮色渐变）+ 雾 / 光追 / 体积光开时，`post_process_impl` 只认 `env_active`（HDRI 预填）才读 HDR 背景，否则一律用 `bg_color(bg, y)` 覆盖，`apply_weather` 写进 HDR 的铅灰暴雨云被整片盖成紫粉渐变；同时 HDR 天空未预填（为 0）时天气按 94% 混在黑底上。修复：`apply_weather` 新增 `sky_prefilled: bool` 参数（`env_active.is_some()`），未预填时 `w_sky = 1.0` 全量写程序化阴云 / 雨云；`post_process_impl` 的 `env_bg` 实参改为 `env_active.is_some() || weather_on`，天气开启时把 HDR 天气天空当不透明背景（晴 / 关天气逐字节不变）。新增回归测试 `s98_rain_sky_replaces_procedural_bg_without_ibl`（无 IBL + bg=1：雨天空 r < 0.92·b 冷调蓝灰、亮度 ≤0.45、与晴暮色带明显色差；关天气后逐字节还原）。实拍 `s98-04-user-config-no-ibl.png`：同样配置下天空变铅灰、动态分辨率收敛 680×689 · 31.8 ms、FPS 60。
- **测试**：新增 `s98_rain_sky_replaces_procedural_bg_without_ibl`（见上）、`s98_rain_preset_is_dark_dense_and_animated`（晴 vs 雨同相机 400×280：改动像素 >20,000、天空带 y<70 平均亮度比晴暗 >0.15、整体均值不高于晴 +0.01、时间 +0.4 s 改动 >1,000 像素、同输入两次逐字节一致证明 8 线程无竞态）；新增 `s98_weather_anim_scale_step_holds_30fps_budget`（59 ms→0.80、45 ms→约 0.685、33/28/37 ms 死区不动、20 ms→×1.05、0.30 下限 / 1.0 上限 / 非法值回 1.0、模拟 54·s²+5 ms 帧耗 24 步内收敛到 <40 ms）；`s92_render_scale…` 不再做 4 ms 级墙钟比较（并行全量测试下实见 full=4.01 ms / half=4.42 ms 假失败），改为确定性断言「0.5 档像素数恰为 1/4 + 上传纹理尺寸同步」。editor-app **201 passed / 1 ignored**（v0.94.0 为 198 + 1），editor-core 47，ui-kit 3，check 0 warning。
- **实拍（release 桌面 exe，1440×900，隔离 `EDITOR_DATA_DIR`；默认相机 170 三角形 · 距 60.0 m；电影预设 + golden_hour HDRI + 雾 + 体积光 + 光追）**：
  - `s98-01-rain-preset.png`：雨 · 动画关（确定性单帧）——铅灰暴雨云全屏替换 HDRI 亮天空、全屏均匀斜雨丝 + 近景粗长雨帘、深色湿地面带积水反光与蓝色水膜、十余个透视椭圆涟漪圈与白色撞击水花；HUD 59.5 ms · 渲染 790×620 · 状态栏 FPS 71；顶栏 `00.095.0`。
  - `s98-02-rain-anim-dynamic-res.png`：雨 · 动画开，启动 6.5 s 后——动态分辨率收敛到 HUD「渲染 579×455 · 170 三角形 · 31.4 ms」（0.73×，落进 30 fps 预算）；画面为运动中另一时刻（雨丝 / 涟漪位置改变，物理读数 风 8.5→10.3 m/s）；FPS 59。
  - `s98-03-rain-perf-card.png`：同 s98-01 配置，右栏滚到「性能」卡——「上次渲染分阶段（合计 47.9 ms）：光栅 13.3 · 阴影图 4.5 · SSAO 6.0 · SSR 0.0 · 光追 1.8 · 大气雾 4.4 · 天气 5.5 · 体积光 8.3 · 后处理 4.1 ms」；HUD 60.4 ms。
  - `s98-04-user-config-no-ibl.png`：用户真实配置（`ibl=false` · `bg=1` · `shadows/ssao=false` · SSR / 光追 / 雾 / 体积光开 · 雨预设 · 动画开），启动 7 s 后——天空已是冷调铅灰暴雨云（不再被暮色渐变盖成紫粉）、密集短斜雨丝 + 湿地面涟漪，动态分辨率收敛 HUD「渲染 680×689 · 172 三角形 · 31.8 ms」，状态栏 FPS 60。
- **调色 / 调试记录**：初版雨实拍地面成白噪「地毯」（远地面像素足迹大于 `noise2(wx·4.2…)` 波长混叠 + 旧积水反射过亮）→ 加 22 m 涟漪距离淡出、压暗 `dark`、提高反射色对比后消除；第二版仍有一条白色水平带，用 `splash_count=false` / `rain_count=false` 二分定位为中景世界立方体雨丝在 ±30 m 远边界 / 地平线压缩堆积 → 改视锥体积采样后白带消失（中间调试图 `rain1–7` 不入库）。
- **产物**：桌面 exe v0.95.0 · 163.1 MB · SHA-256 `ACD820611C3F6689ADBDB2991D7EDB379E276D06CD17C58937D8F49B1C017CA4`；dist 0.95.0（目录 / ZIP / Setup.exe，已完成修复后重打包）。

## v0.94.0 — 2026-12-25

第 97 轮：把本地天气线（`D:\KF\BSHSQ-w11b`）的物理核心移植进编辑器，新增物理驱动天气系统（晴 / 阴 / 雾 / 雨 / 雪 / 暴风雪 6 预设 + 强度 / 气温 / 风速 / 积雪滑杆 + 30 fps 动画）。

- **本地数据来源（只读参考，代码自包含移植进 `editor-app`，不依赖外部 crate）**：`crates/vxl-phys-aero/src/weather.rs` + `weather/{atmosphere,dynamics,fallout,rain}.rs`（湿空气包、Murphy & Koop 饱和压、焓 / 定压饱和平衡）、`D:\KF\BSHSQ-weather\crates\vxl-phys-aero\src\gust.rs`（正弦 + 1/f 阵风）、`crates/vxl-phys-terrain/src/snow.rs`（高度场积雪层：质量守恒 + 8 邻域 Jacobi 休止角松弛）、`docs/WEATHER-ROADMAP.md`（W0 湿空气 → W1 风场 / 阵风 → W2 雨 / Wetness → W3.1 积雪层）。TRIT 原 VFX 库只有 `pvfx:ice/blizzard` 等特效素材，这次接的是真正的天气物理线。
- **物理核心（`editor-app/src/weather.rs`，新文件）**：
  - `saturation_pressure_pa`：Murphy & Koop (2005) 水面饱和压（233.15..=323.15 K，即 −40..50°C，范围外报 `TemperatureOutOfRange`）；`MoistParcel`：水汽 / 云液 / 云冰 / 雨四种混合比 + 比焓（干空气 + 水汽潜热 + 云冰融化潜热），`equilibrate()` 用 32 步二分求定压饱和平衡再按焓投影温度，单测验证凝结量 >0、焓守恒（±1 J/kg）与总水量守恒（±1e-5 kg/kg）。
  - `WindGust`：正弦 + 1/f 值噪声阵风（`speed_delta_at(t)`，同 seed 同 t 逐位一致，`OFF` / `sine` / `pink` 构造器）。
  - `SnowLayer` + `HeightField`：24×24 列（60 m 见方、列距 2.5 m）积雪层；`deposit_at / deposit_uniform / deposit_rate` 按质量（kg，ρ=250 kg/m³）堆积；`settle` 做 8 邻域 Jacobi 休止角松弛（`tanθ=0.7002 ≈ 35°`，单列最多让出 `min(最坏超量, 本列雪厚)` 按各边超量比例分给邻居，f32 残差阈值 `REPOSE_EPS=1e-5 m`，`surface() = base + depth`）；单测：均匀沉积质量对账、点源 12×400 kg 堆积松弛质量守恒、静止坡角落 30–40°、违例归零。
  - `WeatherFrame::from_settings`：6 预设的基础云量 / 湿度 / 降水率（晴 0 / 阴 0 / 雾 0 / 雨 12 mm/h / 雪 6.5 mm/h / 暴风雪 24 mm/h 水当量）× 强度；相态按气温 ≤ −0.5°C 雪 / −0.5..1.5°C 雨夹雪 / ≥ 1.5°C 雨；湿空气包给出水汽压 / 密度 / 云液 / 云冰；`WindGust` 给出有效风速与阵风差；能见度 / 雾色 / 白蒙 / 雨湿 / 积雪量按预设与强度计算；气温 > 0°C 自动融雪（`(1 − T/4).clamp(0,1)`）；`SnowField::from_weather` 按 0.45·cover + 1.5 h 降雪水当量生成 24×24 积雪场（风向 30 m 驻波权重 + 35° 松弛）。`active()` 默认晴（云量 0、无降水、无积雪）返回 false → 整个通道跳过。
  - 预设 (强度, 风速 m/s, 气温 °C, 积雪 0..1)：晴 `(1.00, 2.0, 18.0, 0.00)`、阴 `(0.80, 5.0, 9.0, 0.00)`、雾 `(0.80, 1.2, 4.0, 0.00)`、雨 `(0.75, 8.5, 13.0, 0.00)`、雪 `(0.85, 4.5, -5.0, 0.55)`、暴风雪 `(1.25, 21.0, -18.0, 1.00)`；`apply_preset` 写预设并重置时间相位；`readout_line` 输出可复算物理读数。
- **渲染（`editor-app/src/weather_render.rs`，新文件）**：`apply_weather(hdr, depth, normals, w, h, eye, right, up, fwd, TAN_HALF_FOV, frame)` 在雾之后、体积光之前执行（缩略图 `subset.is_some()` 跳过）：①逐像素几何——云量去饱和 + 偏冷 + 压暗 → 迎雪面（法线朝上 + `SnowField::sample_cm` 世界采样厚薄）覆盖积雪 → 雨湿压暗 + 冷色高光 + 噪声积水反光 → 按能见度 `1 − exp(−dist/vis)` 指数雾化 + 白蒙叠加；天空像素用 3 层 fbm 值噪声画随阵风平移的阴云并叠白蒙；②3D 降水粒子——雪片 2,900×密度系数、雨丝 1,500×系数，相机前 28 m / ±30 m / 高 20 m 空间内按风漂移 + 下落 + 横向飘动环绕循环，透视投影到屏幕后逐像素深度测试（被几何遮挡就跳过），大风时雪片拉成长斜线；③暴风雪屏幕空间阵风条纹（投影风向得到屏幕斜向，320×白蒙×风速系数条，低透明度叠加）；暴风雪雾色用风暴铅灰 `[0.34, 0.39, 0.48]`、白色吹雪 / 雪片近白（HDR 1.0+），保证白蒙里能看清斜向雪线；默认晴帧不调用、逐字节不变。
- **设置 / 缓存 / 动画（`render3d.rs`）**：`RenderSettings` 新增 `weather: u8`（0–5，默认 0）、`weather_intensity: f32`（0.05–1.5，默认 1.0）、`weather_wind: f32`（0–30，默认 2.0）、`weather_temp_c: f32`（−40..40，默认 18.0）、`weather_snow_cover: f32`（0–1，默认 0.0）、`weather_anim: bool`（默认 true）、`#[serde(skip)] weather_time: f32`；`sanitized()` 夹紧 / NaN 回默认；`key()` 31 → 38 槽（时间按 30 fps `floor(t×30)` 量化，且仅当动画开 + 非晴时进键）；`RenderKey.settings: [u32; 38]`；`pass_ms: [f32; 9]`（第 9 项天气）；`SceneRenderer.weather_epoch`：非晴 + 动画开时按 30 fps 推进 `weather_time` 并 `request_repaint_after(33 ms)`，否则归 0；`capture_probe` 清空全部天气字段；`render_pixels_view` 天气 pass 只在启用时记录耗时；预设 1/2/3（电影 / 明亮 / 干净）默认天气 0。
- **UI（`insp_pages.rs`）**：右栏渲染页「预设」卡后新增「天气（物理驱动）」卡：6 个预设 chip（晴 / 阴 / 雾 / 雨 / 雪 / 暴风雪）、强度 / 气温 / 风速 / 积雪 4 个 drag、动画 开 / 关 chip、11 px 物理读数行、来源说明（3–4 行，完整落在右栏内不溢出）；性能卡分阶段文案加入「天气」，合计 9 段（光栅 · 阴影图 · SSAO · SSR · 光追 · 大气雾 · 天气 · 体积光 · 后处理）；`draw_render_page` 性能参数 `[f32; 9]`。
- **测试**：`weather.rs` 6 个单测（`s97_saturation_pressure_matches_murphy_koop` 0°C=611.2 Pa / 50°C=12352 Pa / 200 K 与 373.15 K 越界报错；`s97_moist_parcel_equilibrates_and_conserves_enthalpy`；`s97_wind_gust_sine_pink_and_off`；`s97_snow_layer_conserves_mass_and_relaxes_to_repose`；`s97_weather_presets_produce_expected_phases_and_fields` 6 预设相态 / 能见度 / 积雪 / 升温切雨 / 降温切雪 / 强度与风入物理量；`s97_preset_apply_and_readout`）；`render3d.rs` 集成测试 `s97_weather_presets_render_and_clear_is_bit_identical`（晴天气段 <0.05 ms；暴风雪改写 >15,000 像素、整体更亮 >0.06、同设置同时间逐字节一致；时间推进 1.0 s 改 >200 像素；雪 vs 暴风雪差 >5,000 像素；积雪覆盖改地面 >3,000 像素且下半屏变亮 +400；关回晴逐字节还原且天气段耗归零）；`s83` 补天气字段夹紧 / NaN / 进键 / 30 fps 时间槽量化 / 关动画不进键 / 预设默认；`persist.rs` roundtrip 补 6 字段落盘与旧档默认（晴 / 1.0 / 2.0 / 18.0 / 0.0 / 动画开）且 `weather_time` 不落盘。editor-app **198 passed / 1 ignored**（v0.93.0 为 191 + 7），editor-core 47，ui-kit 3，check 0 warning，release 构建 0 warning。
- **实拍（默认相机 170 三角形 · 距 60.0 m，1440×900，隔离 `EDITOR_DATA_DIR`；s97-01/02 同视角同参数，s97-02 右栏滚到性能卡，s97-03 右栏停在天气卡）**：
  - `s97-01-weather-clear.png`：晴（默认档，天气通道关）——HUD 54.2 ms · 渲染 790×620；右栏 6 个预设 chip 中「晴」高亮，强度 1.00 / 气温 18.00 / 风速 2.00 / 积雪 0.00 / 动画开；物理读数：18.0°C · 1013 hPa · RH 42% · 强度 1.00 · 少云 · 无降水 · 雨 0.0 / 雪 0.0 mm/h · 水汽 5.43 g/kg / 6.53 g/m³ · 云液 0.00 / 云冰 0.00 g/m³ · 风 2.0→2.2 m/s · 能见度 30000 m · 积雪均 0.0 / 峰 0.0 cm · 休止角 0.0°（0 遍）；顶栏 `00.094.0`。
  - `s97-02-weather-blizzard.png`：同视角暴风雪（强度 1.25 / 气温 −18.00 / 风速 21.00 / 积雪 1.00 / 动画开）——风暴灰天空 + 满屏斜向白色吹雪条纹 + 地表厚积雪（塔楼迎雪面覆白、底部保留灰暗轮廓）；HUD 75.5 ms，性能卡「合计 64.0 ms：光栅 13.0 · 阴影图 0.0 · SSAO 6.0 · SSR 0.0 · 光追 1.9 · 大气雾 4.9 · 天气 26.5 · 体积光 8.0 · 后处理 3.8 ms」；与 s97-01 3D 区 798×535 像素差 >2 共 411,530 像素（>12 共 410,227，mean 102.8，max 190）。
  - `s97-03-weather-card.png`：右栏切换后停在「天气（物理驱动）」卡——「暴风雪」chip 高亮、五排参数完整、读数：−18.0°C · 1013 hPa · RH 88% · 强度 1.25 · 阴云 · 雪 · 雨 0.0 / 雪 30.0 mm/h（水当量）· 水汽 0.80 g/kg / 1.11 g/m³ · 云液 0.00 / 云冰 1.37 g/m³ · 风 21.0→20.4 m/s（阵风 −0.6）· 能见度 76 m · 积雪均 36.0 / 峰 64.5 cm · 休止角 5.0°（0 遍）；五排参数与读数完整落在卡内、长说明可随面板滚动；HUD 76.0 ms；顶栏 `00.094.0`。
- **调色试验记录**：首版白蒙目标色 `[0.80, 0.83, 0.89]` 叠加后整屏接近纯白（几何与雪片对比 <15 灰阶），实拍像白雾不像暴风雪；改为风暴铅灰 `[0.34, 0.39, 0.48]` + 雪片 / 条纹提亮到 HDR 1.0–1.16 + 粒子 2,900 / 条纹 320 后，实拍斜向雪线与积雪地面清晰可读（即 s97-02/03）。天气段约 26.5 ms（纯 CPU 单线程：全屏 fbm 阴云 + 3,000 粒子的屏幕投影 / 深度测试 / 线段混合），是下一轮可并行化或把天空 fbm 降到半分辨率的热点。
- **产物**：桌面 exe v0.94.0 · 163.0 MB · SHA-256 `9214502F2B64364FB055546FB4237F66F9C777A72C6DEDFAC467626D791BE355`；dist 0.94.0（目录 / ZIP / Setup.exe）。

## v0.93.0 — 2026-12-24

第 96 轮：新增 CPU BVH 光线追踪反射（纯 CPU 软件混合光追：对金属 / 光滑像素发 1 次反射光线，开启时替代 SSR）。

- **渲染**：`RenderSettings` 新增 `raytrace: bool`（默认关）与 `rt_strength: f32`（0–1.0，默认 0.85，NaN 回默认、夹紧 0–1）；`key()` 29 → 31 槽；预设 1 电影 `raytrace=true / 0.85`、预设 2 明亮 `false / 0.75`、预设 3 干净 `false / 0.85`；`pass_ms` 7 → 8 槽（第 8 项光追，性能卡分阶段文案「光栅 · 阴影图 · SSAO · SSR · 光追 · 大气雾 · 体积光 · 后处理」）；反射探针捕获强制关光追避免递归。开启光追时跳过 SSR（二选一，不重复叠同一高光）。
- **算法**：`RtBvh`（`BvhNode { min, max, left, right, start, count }` + 扁平重排三角形；按最长包围盒轴中位数划分，叶子 ≤ 4 三角形；AABB slab + 显式栈 64 + Möller–Trumbore 求交）。`apply_raytrace(...)`：从光栅可见表面（`depth > 0`、粗糙度 ≤ 0.8、法线有效）重建世界位置 / 世界法线，沿反射向量 `R = 2(N·V)N − V` 发 1 条光线（每像素最多 1 条）；命中点重心插值法线与 UV，按同一套主光阴影 + 材质贴图 + IBL 调用 `shade()` 着色，按 `strength × (1−粗糙度)² × (0.40 + 0.60·min(Fresnel×2.2, 1))` 混入（`hdr = hdr·(1−w) + 命中色·w`）；未命中保留 IBL 环境反射；按行带多线程。BVH 复用阴影图指纹 `shadow_cache_key` 缓存到 `SceneRenderer.rt_cache`，场景变化自动重建，关光追即清空。纯 CPU 混合光追（反射通道），不是 GPU 硬件光追；仓库里没有三进制实现（`TRIT` 只是产品名，底层全是二进制位运算 / f32）。
- **UI**：右栏渲染页「屏幕空间反射（SSR）」与「环境光（IBL）」之间新增「光线追踪（CPU BVH）」卡（开 / 关 chip + 强度 drag + 说明）；顶部简介与性能卡同步。
- **测试**：新增 `s96_cpu_bvh_traces_reflections_and_replaces_ssr`（合成三角形：命中 t=100、重心 (0.25,0.25)、平面外 / 背向不命中；16 三角形多节点 BVH 每个都能命中；真实 crystal_slice + `hdri/golden_hour.hdr`、相机拉近到 7 m、400×280：开光追改写 >100 像素、`pass_ms[7] > 0`、SSR 阶段 <0.05 ms、BVH 入缓存、关掉逐字节还原并清空缓存）；`s83` 补 raytrace 字段 / NaN→0.85 / 夹紧 0 与 1 / 进键 / 预设；persist roundtrip 补落盘与旧档默认（关 / 0.85）；`s93` 分阶段测试同步（SSR 与光追互斥，光追耗时由 s96 覆盖）。editor-app 191 passed / 1 ignored，editor-core 47，ui-kit 3，check 0 warning。
- **实拍（滚轮拉近到 19.0 m，148 三角形 · 20 实体，两张同视角同参数；golden_hour HDRI + 雾 + 体积光 0.70 + SSR/光追二选一）**：
  - `s96-01-raytrace-on.png`：光追开 0.85——HUD 64.5 ms，性能卡合计 52.1 ms = 光栅 20.1 · 阴影图 0.0 · SSAO 9.4 · SSR 0.0 · 光追 2.5 · 大气雾 7.7 · 体积光 8.4 · 后处理 4.0；SSR 0.0 表示被光追替代。
  - `s96-02-raytrace-off.png`：光追关（SSR 开 0.85）——HUD 64.4 ms，合计 52.1 ms = 光栅 20.0 · 阴影图 0.0 · SSAO 9.3 · SSR 2.2 · 光追 0.0 · 大气雾 8.0 · 体积光 8.3 · 后处理 4.2；与开图 3D 区 798×535 像素差 >2 共 7,688 像素、最大 24（水晶与地面反射变化）。
  - `s96-03-raytrace-card.png`：右栏滚到「SSR → 光线追踪（CPU BVH）→ 环境光（IBL）」——开 chip 高亮、强度 0.85、说明完整不溢出；HUD 53.9 ms；顶栏 `00.093.0`。

## v0.92.0 — 2026-12-24

第 95 轮：新增体积光 / 屏幕空间光轴（后处理链里大气雾之后、后处理之前的一段可开关效果）。

- **渲染**：`RenderSettings` 新增 `godrays: bool`（默认关，电影预设默认开）与 `godray_strength: f32`（0–1.0，默认 0.55，NaN 回默认、夹紧 0–1）；`key()` 27 → 29 槽（开关 + 强度进 RenderKey 缓存键）；`pass_ms` 6 → 7 槽（第 7 项体积光，性能卡分阶段文案同步为「光栅 · 阴影图 · SSAO · SSR · 大气雾 · 体积光 · 后处理」）。
- **算法**：`apply_godrays(hdr, w, h, strength)` 纯函数——①把 HDR 里超过 1.0 的亮像素 `max(hdr − 1.0, 0)` 按 4×4 平均降采样到 1/4 分辨率掩码；②取掩码亮度加权中心作为光源屏幕位置（自动跟随 HDRI 太阳 / 强高光，不依赖主光方向，无亮源时不生效）；③每个 1/4 像素朝光源位置走 24 步累加（每步 ×0.94 衰减、出界即停）；④结果双线性叠回全分辨率 HDR（× 强度 × 4.2）。纯屏幕空间近似，不读深度遮挡；开关关闭时逐字节回到无体积光画面。
- **UI**：右栏渲染页「大气雾」与「泛光（Bloom）」之间新增「体积光（屏幕空间光轴）」卡：开 / 关 chip + 强度 drag + 说明（完整落在右栏内，不溢出）。
- **测试**：新增 `s95_godrays_drag_bright_pixels_toward_light_source`（合成 64×48：强度 0 不变、全暗无亮源不变、靠亮斑像素明显提亮且越近越亮、光源移到左侧光束跟到左侧；真实 crystal_slice + `hdri/golden_hour.hdr` 默认相机：开体积光改写 >1000 像素、关掉逐字节还原）；`s83_render_settings_presets_and_sanitize` 补 godrays 字段 / NaN→0.55 / 夹紧 0 与 1 / 进键 / 电影预设默认开；`s83_render_settings_roundtrip_and_old_toml_defaults` 补落盘与旧档默认（关 / 0.55）；`s93` 分阶段测试扩到 7 槽并断言关掉体积光 <0.05 ms。editor-app 190 passed / 1 ignored，editor-core 47，ui-kit 3，check 0 warning。
- **实拍（默认相机，无拖拽，两张同视角同参数 170 三角形 · 距 60.0 m）**：
  - `s95-01-godrays-on.png`：体积光开 0.70——HUD 53.0 ms，分阶段合计 40.6 ms = 光栅 12.4 · 阴影图 4.5（冷启动首帧）· SSAO 6.1 · SSR 1.8 · 大气雾 4.5 · 体积光 7.9 · 后处理 3.3；太阳下方与地面可见成束暖色光柱。
  - `s95-02-godrays-off.png`：体积光关——HUD 45.7 ms，合计 33.3 ms = 光栅 13.0 · 阴影图 4.5 · SSAO 6.1 · SSR 1.8 · 大气雾 4.6 · 体积光 0.0 · 后处理 3.4；与开图 3D 区 798×535 像素差 >2 共 364,688 像素、最大 56。
  - `s95-03-godrays-card.png`：右栏滚到「大气雾 → 体积光（屏幕空间光轴）→ 泛光」——开 chip 高亮、强度 0.70、说明完整不溢出；HUD 53.8 ms；顶栏 `00.092.0`。

## v0.91.0 — 2026-12-24

第 94 轮：按 v0.90 分阶段实测做两项提速——阴影图缓存 + 后处理多线程。

- **阴影图缓存**：`SceneRenderer` 新增 `shadow_cache: RefCell<Option<(u64, ShadowMap)>>`；键 = 世界三角形顶点坐标 + 三角形数 FNV-1a（`shadow_cache_key`；阴影图只依赖这些 + 固定主光，与相机无关）。`render_pixels_view` 命中直接复用（阴影图阶段≈0 ms），场景几何变化 / 键不匹配自动重建；关阴影不触碰缓存。
- **后处理多线程**：`post_process_impl` 三大全屏单线程循环（曝光+背景、泛光 1/4 降采样 + 合成、暗角→ACES→sRGB8）改按行带多线程（`available_parallelism` 1–8 带）；去掉 `mask: Vec<bool>`（等价于 `depth[i] > 0`）；输出逐字节不变（原有后处理单测全过）。
- **实拍对比（电影预设 + HDRI + 雾开，滚轮触发二次渲染让阴影图命中缓存）**：
  - 缩放 1.0：HUD 52.6 → 39.8 ms；合计 40.2 → 27.5 ms = 光栅 12.0 · 阴影图 0.0（原 4.4）· SSAO 5.8 · SSR 1.9 · 大气雾 4.1 · 后处理 3.7（原 10.9）。
  - 缩放 0.5：HUD 18.4 → 13.0 ms；合计 14.9 → 9.5 ms = 光栅 3.6 · 阴影图 0.0（原 4.5）· SSAO 2.0 · SSR 0.9 · 大气雾 1.1 · 后处理 2.0（原 2.7）。
  - 注：冷启动第一帧仍会建一次阴影图（约 4.4 ms），之后同一场景相机怎么转都命中缓存；实拍 s94 用滚轮触发第二帧，所以阴影图显示 0.0。
- **测试**：新增 `s94_shadow_map_is_cached_across_cameras_and_rebuilt_when_scene_changes`（首渲阴影图>0 且入缓存；换相机再渲 <0.05 ms；篡改缓存键触发重建 >0；`shadow_cache_key` 对顶点位移敏感、同输入稳定）；性能卡文案加「阴影图 0 = 命中缓存 / 未启用」；editor-app 189 passed / 1 ignored，editor-core 47，ui-kit 3，check 0 warning。
- **产物**：桌面 exe v0.91.0 · 163.3 MB · SHA-256 `8DD5D79DFF26BE789A30DD2F33025AB234440CF679255AD92E90D28B94312632`；dist 0.91.0。

## v0.90.0 — 2026-12-24

第 93 轮：渲染分阶段耗时剖析（性能卡显示光栅 / 阴影图 / SSAO / SSR / 大气雾 / 后处理 6 段耗时）。

- **渲染统计**：`SceneRenderer` 新增 `pub pass_ms: std::cell::Cell<[f32; 6]>` = [光栅, 阴影图, SSAO, SSR, 大气雾, 后处理]（ms）；`render_pixels_view` 在各阶段前后用 `Instant` 计时，未启用阶段≈0。探针捕获 / 缩略图也走同一函数，主视口 `render_cache` 随后覆盖为正式尺寸耗时。
- **UI**：右栏「性能」卡在渲染缩放下方显示「上次渲染分阶段（合计 X ms，不含天空预填 / 场景准备）：光栅 … · 阴影图 … · SSAO … · SSR … · 大气雾 … · 后处理 … ms」；`draw_render_page` 增第 6 参 `pass_ms: [f32; 6]`（kernel_scene 3 处调用 + temp 页 + 测试调用同步）。
- **实测（实拍 s93，电影预设 + HDRI golden_hour + 雾开）**：
  - 缩放 1.0（渲染 790×620，HUD 52.6 ms）：合计 40.2 ms → 光栅 12.7 · 阴影图 4.4 · SSAO 5.8 · SSR 1.9 · 大气雾 4.4 · 后处理 10.9 ms（其余约 12 ms 为天空预填 / 场景准备 / 纹理上传）。
  - 缩放 0.5（渲染 395×310，HUD 18.4 ms）：合计 14.9 ms → 光栅 3.6 · 阴影图 4.5 · SSAO 2.0 · SSR 0.8 · 大气雾 1.2 · 后处理 2.7 ms（阴影图与分辨率无关，占比升到约 30%）。
- **试验记录（未采纳）**：试过「半分辨率 SSR」（2×2 降采样 → apply_ssr → 反射增量双线性叠回全分辨率），真实 crystal_slice 场景里全分辨率 SSR 仅 6.6 ms（SSR 像素少），降采样 + 回插的固定开销约 4 ms 反而更慢（10.6 ms），已完整回退未进版本。
- **测试**：新增 `s93_pass_timings_break_down_real_render_stages`（电影预设全开 480×330：6 段均 >0 且 <5000 ms；关阴影 / SSAO / SSR / 雾后对应阶段 <0.05 ms，光栅与后处理仍 >0）；editor-app 188 passed / 1 ignored，editor-core 47，ui-kit 3，check 0 warning。
- **产物**：桌面 exe v0.90.0 · 163.3 MB · SHA-256 `DE81022B0C217C5537824667E114FA47630D9D76EA28824F8E75830A13357E35`；dist 0.90.0。

## v0.89.0 — 2026-12-24

第 92 轮：渲染缩放（半分辨率性能档）。

- **设置**：`RenderSettings` 新增 `render_scale: f32`（0.5–1.0，默认 1.0）→ 缓存键 27 槽；4 个预设均 1.0；`ui.toml` `[render]` 落盘，旧档默认 1.0，NaN/∞ 回 1.0、越界夹 [0.5, 1.0]。
- **渲染**：`render_cache` 按 `round(w×scale) × round(h×scale)` 作为内部渲染分辨率，线性纹理采样放大到显示尺寸；缩略图 / 探针捕获 / 导出不受影响；HUD「渲染 宽×高」显示实际内部分辨率（790×620 → 395×310）。
- **UI**：右栏「预设」与「曝光与色调」之间新增「性能」卡：渲染缩放 0.05 步进 + 0.5–1.0 说明。
- **实拍**：s92-01（缩放 1.00：渲染 790×620 · 53.2 ms）vs s92-02（缩放 0.50：渲染 395×310 · 17.2 ms，3.1× 提速，画面线性放大略软）。
- **测试**：新增 `s92_render_scale_renders_fewer_pixels_and_updates_hud_size`（1.0→400×300 / 0.5→200×150 且更快 / 0.75→300×225，纹理尺寸同步）；insp 预设/夹紧/进键、persist 落盘与旧档默认同步；editor-app 187 passed / 1 ignored，editor-core 47，ui-kit 3，check 0 warning。
- **产物**：桌面 exe v0.89.0 · 163.3 MB · SHA-256 `BBF53C8BB4380840470111AE46A275984A773398D38D4EDD443F8173FEBA998A`；dist 0.89.0。

## v0.88.0 — 2026-12-24

### 第 91 轮：反射探针（6 面场景捕获 → 64×32 环境贴图驱动 IBL 漫反射 / 高光反射）
- **探针捕获**（`editor-app/src/render3d.rs`）：
  - `render_pixels_subset` 的相机 / 投影 / HDRI 天空预填抽出为 `render_pixels_view(scene, subset, eye, right, up, fwd, tan_half, rs, w, h)`（`render_pixels_subset` 是 OrbitCam + `TAN_HALF_FOV` 的薄包装；探针捕捉传 `tan_half = 1.0`，即 90° 立方体面 + 简化 `RenderSettings`）。
  - `capture_probe(scene, pos)`：从探针位置朝 ±X / ±Y / ±Z 六面各渲一张 **48×48** 简版视图（关阴影 / SSAO / SSR / 雾 / 泛光 / 暗角 / 色调映射，曝光 1.0，背景不透明暮色渐变；HDRI 开启时天空与光照照常进捕获）；每面按 `(right = up × fwd, up' = fwd × right)` 手性建基；把 6 面按世界方向（`env_uv_to_dir` 64×32 等距柱状方向 → 取与方向点积最大的面 → `dr = d·right / d·fwd`、`du = d·up / d·fwd` 反投影）双线性重采样成 **64×32** 线性环境（sRGB8 → 线性 ×2.5 查表，夹 0..16），再 `EnvMap::from_rgb` 建预滤波 mip 链与 32×16 辐照度图。
  - `SceneRenderer` 新增 `probe_map: Option<EnvMap>`、`probe_key: Option<[u32; 11]>`、`pub probe_status: String`；`sync_probe(scene)` 在 `paint` 开头（`sync_env` 之后）按需捕获：关闭时清缓存并显示「未启用反射探针（用 HDRI / 程序化环境）」；指纹（`probe_key_of` = 场景签名 + 探针位置 X/Y/Z + HDRI 路径哈希 + 旋转 + 亮度 + IBL 开关 / 强度 + 背景）变化才重捕获，成功显示「已捕获 64×32 · 6 面 48² · N ms」。
  - 着色：`probe_active = rs.probe && probe_map 存在 && probe_key == 当前指纹`；`shade_env` 在探针激活时用 `probe_map`，否则用 HDRI / 程序化环境；**天空背景预填、雾色、`post_process` 的 env_bg 仍用原 `env_active`**（HDRI / 程序化背景不变）。IBL 关但探针开时 `ibl_strength` 记 1.0 让探针独立生效（IBL 开则沿用 `ibl_strength`）。全分辨率渲染仍只跑一次，探针捕获只在指纹变化时发生（实拍 7.4 ms）。
- **设置**（`RenderSettings`）：新增 `probe: bool`（默认关）、`probe_x / probe_y / probe_z: f32`（mm，默认 0 / 1600 / 0 ≈ 水晶簇中心；`sanitized` 夹 ±200000，非有限回默认）；均进 `key()` 与 `ui.toml` `[render]`；`RenderKey.settings` 扩为 `[u32; 26]`；预设全部默认关（保留 HDRI / 程序化环境）。
- **右栏「反射探针」卡**（`insp_pages.rs`，IBL 卡与大气雾卡之间）：探针 开 / 关 chips、位置 X / Y / Z（步进 50 mm，单位 mm）、捕获状态文案（细体着色：已捕获 accent / 失败 err）+ 说明；`draw_render_page` 新增 `probe_status: &str` 参数（`kernel_scene.rs` 3 处调用点同步传 `&renderer.probe_status`）；顶部管线说明更新为「… → IBL / HDRI / 反射探针环境光 → 大气雾 → …」。
- **验收**：`cargo test -p editor-app --offline` **186 passed / 0 failed / 1 ignored**、editor-core **47 passed**、ui-kit **3 passed**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测 `s91_probe_captures_scene_environment_and_changes_ibl_shading`（真实 crystal_slice：未 sync 开探针不崩且等于关探针画面；sync 后 `probe_status` 以「已捕获 64×32」开头、`probe_map` 尺寸 64×32 且上下半球采样不同；开探针 >2000 像素被改写；相同输入二次 sync 不重捕获（状态文案不变）；`probe_x = 6000` 重捕获且画面变化；关闭探针后缓存清空、画面完全回到关探针）；`insp_pages` 测试补 4 字段进键 / NaN 默认 0 / 越界夹紧 ±200000 / 默认位置 (0,1600,0) / 电影预设不开探针；`persist` 测试补 4 字段落盘与旧档默认。
- **实拍**（电影预设 + PCSS + SSAO + SSR 0.85 + IBL 0.85 + `hdri/golden_hour.hdr` 旋转 0°，雾关）：`shots/s91-01-probe-on.png`（探针开 位置 (0,1600,0)，右栏「反射探针」卡完整可见：开高亮、X 0.00 / Y 1600.00 / Z 0.00、状态「已捕获 64×32 · 6 面 48² · 7.4 ms」；HUD 48.6 ms；地面由深蓝转亮冷灰蓝、石塔转灰紫）、`shots/s91-02-probe-off.png`（同视角探针关：关高亮 +「未启用反射探针（用 HDRI / 程序化环境）」，HUD 48.1 ms）；3D 区域 798×535 约 **14.3%** 像素差异 >12（61,183 像素），mean 5.9 / max 116。
- **边界**：单探针、全局替换着色用环境（无距离权重 / 多探针混合）；**48² × 6 面 LDR 捕获**（高光裁到 1.0，sRGB ×2.5 近似 HDR，反射清晰度受限）；捕获时关阴影 / SSAO / SSR / 雾 / 泛光 / 色调映射（简版光照）；探针不改变天空背景与雾色；无探针可见性 gizmo，无自动跟随相机 / 实体；每次捕获 6 次小视图渲染（约 7 ms，仅指纹变化时）。

## v0.87.0 — 2026-12-24

### 第 90 轮：大气雾（距离雾 + 指数高度衰减 + 太阳前向散射 + HDRI 地平线雾色）
- **大气雾核心**（`editor-app/src/render3d.rs` 新增 `apply_atmosphere_fog`）：
  - 只雾化几何像素（`depth > 0`），天空背景保持原样；位置在 SSR（3.6）之后、后处理（4）之前（`rs.fog && rs.fog_density > 0.001`）。全分辨率、按行带多线程，每像素独立改行块。
  - 消光：`σ = fog_density × 0.018 /m`，`τ = σ × [(1 − fog_falloff)·T + fog_falloff·∫exp(−y/H)dt]`，`H = 5 m`，世界高度由相机 `eye.y` 与视线 `ray.y` 解析积分 `∫ exp(−(eye_y + ray_y·t)/H) dt = exp(−eye_y/H)·(1 − exp(−k·T))/k`（`k = ray_y/H`，`|k| < 1e-4` 用极限 `exp(−eye_y/H)·T`），高度项夹到 `[0, T]` 防止穿地后密度发散；雾量 `f = 1 − exp(−τ)` 夹 `≤ 0.95`，混合 `hdr = hdr·(1−f) + fog_col·f`。
  - 雾色：HDRI 启用时对 16×9 低分辨率网格取「同方位、地平线上方 0.14（≈8°）」的 HDRI 辐射（先按 `hdri_rot` 旋转方向、再乘 `hdri_exposure`，夹 0..16），按屏幕坐标双线性插值省采样；无 HDRI 用暮色地平线色 `bg_color(1/2, 0.62)`；再叠加主光方向（`KEY_DIR`）前向散射亮雾 `s⁸ × fog_sun × 0.85 × KEY_COL`（s = ray·KEY_DIR，四次方平方避免 powf）。
  - `RenderSettings` 新增 `fog: bool`（默认关，旧场景观感不变）、`fog_density: f32`（0..=2.0，默认 0.45）、`fog_falloff: f32`（0..=1.0，默认 0.50）、`fog_sun: f32`（0..=1.0，默认 0.55）；均进 `key()` 与 `ui.toml` `[render]`；`RenderKey.settings` 扩为 `[u32; 22]`；预设「电影」开雾（密度 0.55 / 高度衰减 0.50 / 太阳散射 0.65），其余预设默认关。
- **右栏「大气雾」卡**（`insp_pages.rs`）：IBL 卡与泛光卡之间；雾 开 / 关 chips、密度 0–2.0、高度衰减 0–1.0、太阳散射 0–1.0 + 说明；顶部管线说明更新为「… → IBL / HDRI 环境光 → 大气雾 → 曝光 → …」。
- **验收**：`cargo test -p editor-app --offline` **185 passed / 0 failed / 1 ignored**、editor-core **47 passed**、ui-kit **3 passed**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测 2 个：`s90_fog_blends_distance_height_density_and_sun_scatter`（合成 32×24：天空不变、1 m 近处几乎不变、60 m 远处明显拉向暮色地平；密度 0.2 更轻；30 m 高空 falloff=1 几乎无雾而 falloff=0 仍有距离雾；视线正对主光时雾色被前向散射提亮）、`s90_fog_hazes_real_scene_geometry_not_sky`（真实 crystal_slice：透明背景像素 0 改动、几何像素 >3000 像素被雾改写）；`insp_pages` 测试补 4 字段进键 / NaN 与越界夹紧 / 电影预设默认开雾；`persist` 测试补 4 字段落盘与旧档默认（关 / 0.45 / 0.50 / 0.55）。
- **实拍**（电影预设 + PCSS + SSAO + SSR 0.85 + IBL 0.85 + `hdri/golden_hour.hdr` 旋转 0°）：`shots/s90-01-fog-on.png`（雾开 密度 0.60 / 高度衰减 0.50 / 太阳散射 0.55，右栏「大气雾」卡完整可见，HUD 53.0 ms，塔楼与地面沉入金色雾霭）、`shots/s90-02-fog-off.png`（同视角雾关，HUD 48.3 ms，地面回冷蓝、石塔清晰）；3D 区域 798×535 约 **14.9%** 像素差异 >12（63,543 像素），mean 11.4 / max 232。
- **边界**：只在后处理前对几何像素做单次散射近似（无体积阴影 / 光柱、无时间累积）；雾色取自 HDRI 或固定暮色地平线，不是逐帧物理大气；高度特征高度固定 5 m；无雾动画 / 关键帧。

## v0.86.0 — 2026-12-24

### 第 89 轮：屏幕空间反射（SSR）+ HDRI 旋转与亮度（对齐太阳 / 主光）
- **屏幕空间反射 SSR**（`editor-app/src/render3d.rs` 新增 `apply_ssr`）：
  - 光栅化新增每像素材质缓冲 `gloss`（2 通道 `[roughness, metallic]`，由 `raster_band` 写入，背景默认 `[1.0, 0.0]`）；与 SSAO 的视空间法线 / 深度缓冲共用。
  - `apply_ssr(hdr, depth, normals, gloss, w, h, strength)`：对 `depth > 0` 且 `roughness ≤ 0.8` 的光滑 / 金属像素，按视空间法线（翻到朝相机一侧）算反射向量 `R = 2(N·V)N − V`；`R` 背离相机（`R.z > −0.06`）交给环境贴图。沿屏幕空间从 `P + N·max(z×0.004, 1) mm` 起步进：**最多 44 步、步长 `max(z×0.005, 1)` 每步 ×1.07、最远 `z×2.5`**，首步按像素哈希抖动 0.30–1.0 打散步进条纹。投到屏幕后若在 `[0.5, w−1)` 外 / `q.z ≤ 0.5` 提前结束；命中判定 `0 < q.z − z_scene < max(z_scene×0.05, 2)`（深度差在厚度内 = 命中；穿到更近物体身后 = 遮挡停止）。
  - 命中权重 `强度 × (1−粗糙度)² × (0.40 + 0.60·min(1, Fresnel×2.2))`，Fresnel = Schlick（`f0 = 0.04·(1−m) + 0.45·m`），再乘屏幕边缘 6% 渐隐（`min(w,h)×0.06`）与命中距离渐隐 `0.35 + 0.65·min(1, 1.5·(1−t/max_t))`，上限 0.9；命中处 HDR 取 3×3 几何像素平均压低噪点；混合 `hdr = hdr·(1−w) + 反射色·w`（替代原天空反射）。全分辨率、按行带多线程。
  - 流水线位置：光栅化 → SSAO（3.5）→ **SSR（3.6）** → 后处理。`RenderSettings` 新增 `ssr: bool`（默认开）与 `ssr_strength: f32`（0..=1.0，默认 0.65；0 = 关），进缓存键；预设「电影」0.85 /「明亮」0.50 /「干净」0.65；`ui.toml` `[render]` 落盘（旧档缺省开、0.65）。`RenderKey.settings` 扩为 `[u32; 18]`。
- **HDRI 旋转与亮度**（v0.86.0 续，`render3d.rs` / `insp_pages.rs`）：
  - `RenderSettings` 新增 `hdri_rot: f32`（度，默认 0，`sanitized` 环绕到 `[0, 360)`：-30 → 330、720 → 0）与 `hdri_exposure: f32`（0.1..=8.0，默认 1.0）；两者进缓存键并随 `ui.toml` 落盘；预设默认 0° / 1.0。`RenderKey.settings` 18 槽。
  - `env_rotate_dir(dir, rot_deg)`：环境绕 +Y 旋转 rot 度（局部 = `[x·c − z·s, y, x·s + z·c]`）。**天空背景**采样方向先旋转再乘 `hdri_exposure`（夹 0..64）；**IBL 漫反射** `irradiance(rotate(n)) × exposure`、**IBL 高光** `specular(rotate(refl), roughness) × exposure`；`ibl_strength` 仍独立乘。程序化天空不受影响。
  - 右栏「渲染」页「环境光（IBL）」卡加「旋转 0–360°」（步进 0.5）与「亮度 0.1–8.0」（步进 0.01）两行；说明更新（旋转对齐 HDRI 太阳与主光 / 亮度只缩放 HDRI 天空与环境光）。
- **右栏 SSR 卡**（`insp_pages.rs`）：SSAO 卡后新增「屏幕空间反射（SSR）」卡（开 / 关 chips + 强度 0–1.0 + 说明）；顶部管线说明更新为「… → SSAO → SSR → IBL / HDRI → …」。
- **验收**：`cargo test -p editor-app -p editor-core -p ui-kit --offline`：editor-app **183 passed / 0 failed / 1 ignored**、editor-core **47 passed**、ui-kit **3 passed**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测 3 个：`s89_ssr_blends_screen_space_reflection_into_glossy_pixels`（合成 48×48 深度 / 法线 / 材质缓冲：强度 0 不改、粗糙度 1.0 不参与、光滑倾斜面反射把左侧亮块颜色混进平面、亮块自身不变）、`s89_ssr_changes_real_scene_glossy_surfaces`（真实 crystal_slice：SSR 开关改变光滑水晶像素）、`s89_hdri_rotation_aligns_sun_and_exposure_scales_env`（`env_rotate_dir` 旋转还原恒等、旋转 140° 真实场景 >3000 像素变化、亮度 0.35 天空上沿明显压暗 / 整体变暗）；`insp_pages` 测试补 SSR 开关 / 强度与 HDRI 旋转 / 亮度进键、NaN 夹回默认、负角 / 720° 环绕；`persist` 测试补 `ssr` / `ssr_strength` / `hdri_rot` / `hdri_exposure` 落盘与旧档默认。实拍 `shots/s89-01-ssr-on.png` / `s89-02-ssr-off.png`（SSR 开 48.8 ms / 关 45.6 ms，宽景 60 m 只有水晶簇 roughness 0.18 参与，SSR 改动集中在晶簇中段，3D 区域 18 像素 >4、max 38；石台 0.88 / 地面 0.82 粗糙度 >0.8 不参与）、`shots/s89-03-hdri-rotated.png` / `s89-04-hdri-rot0.png`（HDRI 旋转 140.00 vs 0.00：天空由金色黄昏转为粉紫暮霭、太阳离开视野、场景受光转冷；3D 区域 798×535 约 **81.4%** 像素差异 >12（34.8 万），mean 71.9 / max 261；HUD 49.0 ms / 48.0 ms）。
- **边界**：SSR 只在屏幕空间内（屏幕外仍由 IBL / HDRI 环境兜底），仅 1 层反射（不递归），粗糙度 > 0.8 不参与，厚度按 5% 深度估计；无 HDRI 旋转动画 / 关键帧；亮度不作用于主光 / 补光。

## v0.85.0 — 2026-12-24

### 第 88 轮：HDRI 环境贴图（.hdr 解析 + 等距柱状天空背景 + 预滤波 mip + 辐照度图）
- **Radiance RGBE（.hdr）解析**（`editor-app/src/render3d.rs` 新增 `parse_hdr_rgbe` / `EnvMap`）：
  - 读 `#?RADIANCE` / `#?RGBE` 头与 `FORMAT=32-bit_rle_rgbe`（或 `32-bit_rle_xyze`）格式声明、`-Y H +X W` / `+Y H +X W` 等距柱状分辨率；支持**新式 RLE**（`2 2 hi lo` 行头 + 四通道游程/字面量）与**未压缩行**（宽 < 8 或普通平铺）；旧式 `1,1,1,count` RLE、截断、非 HDR、尺寸超限（>16384 或 >3200 万像素）等给出明确错误，不 panic、不做越界读。RGBE → 线性 f32（`m × 2^(e−136)`，单通道夹 0..64 防 HDR 火点）；大于 1024×512 的图先整数倍盒式降采样。
  - 加载时构建：**预滤波 mip 链**（基图逐层 2×2 盒式下采样，最多 7 层 / 16×16）用于粗糙度高光；**32×16 余弦加权辐照度图**（每格 64 个 Hammersley 半球方向取平均）用于漫反射环境光。
  - 等距柱状映射：`u = atan2(x,z)/2π + 0.5`、`v = 0.5 − asin(y)/π`（行 0 = 天顶 +Y，u=0.5 朝 +Z）；`sample_dir` 基图双线性（u 环绕 / v 钳制）、`irradiance` 辐照度图双线性、`specular(dir, roughness)` 按 `roughness × (mip 层数−1)` 在相邻两层 mip 间线性混合。取样用自写快速 `atan2` / `asin` 近似（误差 <0.002 rad，比 libm 省时）。
- **渲染接入**：
  - `RenderSettings` 新增 `hdri: String`（默认空 = 程序化天空；相对路径落在 assets 目录如 `"hdri/golden_hour.hdr"`，绝对路径直接用；`sanitized` 去首尾空白并截到 512 字符）；`key() -> [u32; 14]` 追加 HDRI 路径哈希；`ui.toml` `[render]` 新增 `hdri`，旧档自动默认空。`RenderSettings` 因此不再是 `Copy`（改 `Clone`）。
  - `SceneRenderer` 新增 `env_map` / `env_loaded_path` / `pub hdri_status`、`load_hdri(path)`、`resolve_hdri_path`、`sync_env`；`paint()` 每帧比较 `settings.hdri` 变化才从磁盘加载（不反复读盘），失败清空环境并更新状态文案（不崩、不残留旧环境）。
  - IBL 开且强度 > 0 且 HDRI 就绪时：**背景**按相机射线预填 HDRI 天空进 HDR（半分辨率取样 + 双线性放大，天空为不透明背景走曝光 / 泛光 / 暗角 / 色调映射，新增 `post_process_impl(..., env_bg)`，保留 `post_process` 兼容）；**漫反射**改用 HDRI 辐照度图（`shade(..., env, ...)`），**高光**改用 `EnvMap::specular(refl, roughness)`；未加载 HDRI 时保持程序化天空 + 程序化太阳光斑完全不变。IBL 关 = 环境光与 HDRI 天空一起停，回到上方「背景」设置。
- **右栏「渲染」页「环境光（IBL）」卡**：新增 HDRI 路径输入框（留空提示「留空 = 程序化天空」）、`示例`（填 `hdri/golden_hour.hdr` 并开 IBL）/ `清除` chips、状态行（已加载显示尺寸 + 峰值亮度、失败红色提示、未加载灰色）；切换预设 / 恢复默认保留 HDRI 选择。**窗口级拖放**：把 `.hdr` 拖进窗口直接设为 HDRI 并开 IBL（Blender 式，不登记素材库），拖放提示同步更新。
- **示例 HDRI 资产**：`assets/hdri/golden_hour.hdr`（1024×512 等距柱状 RGBE 新式 RLE，263 KB），由 `tools/gen_hdri_golden_hour.py` 纯程序化生成：金色黄昏天空（钴蓝天顶 → 暖橙地平）、低角度太阳光斑（方位 48° / 仰角 7.5°）、薄云带、深色地面与地平线反光。
- **验收**：`cargo test -p editor-app -p editor-core -p ui-kit --offline`：editor-app **180 passed / 0 failed / 1 ignored**、editor-core **47 passed**、ui-kit **3 passed**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测 4 个：`s88_hdr_rgbe_parses_flat_and_new_rle_rows`（未压缩行 / 新式 RLE / 截断 / 非 HDR 报错）、`s88_envmap_irradiance_and_specular_from_synthetic_sky`（方向互逆、辐照度朝天偏蓝、太阳亮点、粗糙度越光滑高光越集中）、`s88_golden_hour_hdr_loads_and_builds_env`（示例资产 1024×512、天顶蓝、太阳强光斑 >5、太阳侧地平更暖、天空辐照 > 地面）、`s88_hdri_drives_sky_background_and_scene_lighting`（真实 crystal_slice：程序化背景透明 → HDRI 背景 alpha 255 不透明、上沿天顶比地平线暗、几何受光 >200 像素变化、加载失败报错、清空恢复）。`insp_pages::tests::s83_render_settings_presets_and_sanitize` 补 HDRI 去空白 / 进缓存键 / 首尾空白不改键；`persist` 测试加 `hdri` 落盘与旧档默认。实拍 `shots/s88-01-hdri-golden-hour.png`（HDRI golden_hour：金色黄昏天空 + 太阳 + 暖色环境光，右栏 IBL 卡完整可见含「已加载 HDRI 1024×512 · 峰值亮度 20.1」，48.4 ms）与 `s88-02-hdri-procedural.png`（同一视角程序化天空：暮色渐变背景偏冷，34.9 ms）；两图视口约 93% 像素（44.9 万）明显变化，mean 90.6 / max 198。性能：初版 HDRI 渲染 101.6 ms，加快速三角近似 + 天空半分辨率取样后降到 48.4 ms（程序化 34.9 ms）。
- **边界**：只支持 Radiance `.hdr`（RGBE，新式 RLE / 未压缩），不支持 `.exr` / `.png` / 旧式 RLE；无 HDRI 旋转 / 曝光参数（靠 IBL 强度调节）、无局部反射探针与遮挡；辐照度图 32×16 是低频近似，mip 预滤波是粗糙度近似（非 GGX 重要性采样卷积）。

## v0.84.0 — 2026-12-24

### 第 87 轮：程序化 IBL 环境光（天空渐变 + 太阳光斑 + 环境反射）
- **程序化 IBL**（`editor-app/src/render3d.rs` 新增 `env_irradiance(n)` / `env_specular(dir, roughness)`）：
  - 漫反射环境辐照：按法线 y 方向在「地面反弹 [0.085,0.080,0.095] / 暮色地平 [0.30,0.24,0.30] / 蓝天顶 [0.14,0.19,0.36]」之间插值；`shade()` 用 IBL 辐照替换大部分原固定环境光（`amb = amb×keep + irr×s×0.95`，`keep = 1 − 0.65×min(s,1)`），天顶偏冷蓝、侧面偏暖紫、朝下更暗。
  - 高光环境反射：按反射向量在「地面 / 暮色地平 [0.46,0.33,0.36] / 蓝天顶 [0.16,0.22,0.44]」之间取色，再叠加主光太阳光斑（`lobe = pow(max(dir·ld,0), 6 + (1−roughness)²×150) × (0.35 + 0.65×(1−roughness))`，太阳色 `[1.45,1.32,1.12]`）；`shade()` 用 `f0 = mix(0.04, base, metallic)` 的 Schlick Fresnel 与 `(1 − 0.35×roughness)` 粗糙度衰减加到 HDR。光滑水晶（roughness 0.18）得到集中高光，粗糙地面 / 石塔得到宽而柔的环境泛光，掠射角有 Fresnel 提亮。
- **`RenderSettings` 扩展**：新增 `ibl: bool`（默认 `true`）、`ibl_strength: f32`（0..=2.0，默认 0.65，NaN 回 0.65；0 = 回到固定环境光）；`key() -> [u32; 13]`、`RenderKey.settings` 扩为 `[u32; 13]`；预设：默认 0.65、电影 0.85、明亮 0.55、干净 0.65。`RasterCtx` / `shade` 透传 `ibl_strength`（关掉时传 0）；`ui.toml` `[render]` 新增 `ibl` / `ibl_strength`，旧档缺字段自动默认。
- **右栏「渲染」页新增「环境光（IBL）」卡**（位于 SSAO 与 泛光（Bloom）之间）：IBL 开 / 关 chip、强度 `drag_value 0.01`（0–2.0）、说明；顶部说明更新为「主光方向阴影（PCSS 软阴影）→ SSAO 环境光遮蔽 → IBL 环境光 → 曝光 → 泛光 → 暗角 → ACES 色调映射 → sRGB」。
- **验收**：`cargo test -p editor-core -p ui-kit -p editor-app --offline`：editor-core **47 passed**、ui-kit **3 passed**、editor-app **176 passed / 0 failed / 1 ignored**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测：`render3d::tests::s87_env_ibl_gradient_and_sun_lobe`（天顶比地面更蓝、地平比天顶暖、对准主光反射出现明显太阳光斑且光滑表面比粗糙更集中）、`render3d::tests::s87_ibl_toggle_changes_real_scene_pixels`（真实 crystal_slice 开关 IBL：像素变化 >50、整体提亮 / 染色、亮青水晶不被吃掉）；`insp_pages::tests::s83_render_settings_presets_and_sanitize` 补 IBL 默认 / 夹紧 / 指纹；`persist` 测试过滤 `ibl` 行。实拍 `shots/s87-01-ibl-on.png`（IBL 开 · 强度 0.85，地面更亮偏冷蓝、石塔偏暖，33.7 ms · 78 FPS）、`s87-02-ibl-off.png`（同一视角 IBL 关，地面与石塔回暗，34.4 ms · 84 FPS）。开关 IBL 视口约 6.1 万像素发生明显变化（>12 色阶），差异显著。
- **边界**：IBL 为程序化解析环境（非 HDR 立方体贴图），不能导入外部 HDRI；只有天空渐变 + 一盏主光太阳光斑，无遮挡 / 局部探针；与 SSAO 独立（SSAO 乘在最终 HDR 上，也压 IBL）。

## v0.83.0 — 2026-12-24

### 第 86 轮：PCSS 接触硬化软阴影（16 样本遮挡搜索 + 自适应半径 PCF）
- **PCSS 软阴影**（`editor-app/src/render3d.rs` `ShadowMap::sample(pos, n, softness)`）：`softness <= 0` 保留 v0.81 固定 3×3 PCF；`> 0` 时先做 16 样本 Vogel 盘遮挡搜索（`search_r = 3.0 + 4.0×softness` texel，筛出 `occ > pl + bias` 的遮挡物并求平均遮挡深度），再按 `penumbra = (avg - pl) × 光源角半径 / texel` 计算自适应 PCF 半径（`0.75..10 texel`，16 样本 Vogel 盘 + 中心样本），`ang = 0.02 + 0.12×softness` rad。靠近遮挡物 penumbra 小、接触处保持锐利；遮挡物越远 penumbra 越大、阴影越柔和。
- **`RenderSettings` 扩展**：新增 `shadow_softness: f32`（0..=1.0，默认 0.55，NaN 回 0.55）；`key() -> [u32; 11]`、`RenderKey.settings` 扩为 `[u32; 11]`；预设：默认 0.55、电影 0.78、明亮 0.45、干净 0.55。`RasterCtx` / `shade` 透传 `shadow_softness` 到 `ShadowMap::sample`；`ui.toml` `[render]` 新增 `shadow_softness`，旧档缺字段自动默认。
- **右栏「阴影」卡新增「软阴影」行**：`drag_value 0.01` 范围 0–1.0，说明「1024² 正交深度图；软阴影 = PCSS（16 样本遮挡搜索 + 自适应半径 PCF），靠近遮挡物锐、越远越柔；0 = 固定 3×3 PCF。只压主光直射，环境光与补光不动」；顶部说明改为「主光方向阴影（PCSS 软阴影）→ SSAO 环境光遮蔽 → …」。
- **验收**：`cargo test -p editor-core -p ui-kit -p editor-app --offline`：editor-core **47 passed**、ui-kit **3 passed**、editor-app **174 passed / 0 failed / 1 ignored**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测：`render3d::tests::s86_pcss_softens_penumbra_while_contact_stays_dark`（遮挡板正下方仍近全黑、远处受光、扫过阴影边缘 PCSS 半影过渡点数明显多于 3×3 PCF 且最大差异 >0.1）、`render3d::tests::s86_pcss_softness_changes_real_scene_pixels`（真实 crystal_slice 软 / 硬阴影像素变化、最大差异 >20、整体不变暗）；`insp_pages::tests::s83_render_settings_presets_and_sanitize` 补软阴影默认 / NaN 夹紧 / 指纹。实拍 `shots/s86-01-pcss-soft-shadows.png`（软阴影 0.78，32.7 ms · 86 FPS）、`s86-02-pcss-hard-shadows.png`（软阴影 0.00，29.0 ms · 87 FPS；边缘明显更锐）。
- **边界**：单张 1024² 阴影图仍每帧重建；PCSS 每受光像素最多 16 次遮挡搜索 + 17 次 PCF 深度读取，790×620 约 +3.7 ms；只有主光一盏方向光；无 PCSS 可变光源尺寸 UI（仅 0–1 柔和度滑块）。

## v0.82.0 — 2026-12-24

### 第 85 轮：SSAO 环境光遮蔽（12 样本半球 + 3×3 模糊）
- **屏幕空间环境光遮蔽**（`editor-app/src/render3d.rs` 新增 `apply_ssao`）：全分辨率深度（存 `invz`）+ 视空间法线缓冲 + 非自发光权重缓冲；每像素 12 个半球样本（黄金角分布、半径随样本序号增大，按像素 hash 旋转采样盘），半径 `(z × 0.018).clamp(150, 1600) mm`、bias `(radius × 0.035).max(2)`，投影采样点深度差落在 radius 内按距离衰减累加遮蔽，`ao = (1 - occ/12 × 2.4).clamp(0,1)`；3×3 盒式模糊去噪（背景保持 1）后按 `f = 1 - strength × (1 - ao) × wt` 乘进 HDR；按行带 `std::thread::scope` 并行。
- **自发光保护**：`shade()` 返回值扩为 `([f32; 3], f32)`，第二项 `ao_w = 1 - 自发光亮度 / 总亮度`（全自发光时 0）；发光水晶不参与 SSAO 暗化，普通地板 / 石塔 / 雕塑正常受遮蔽。
- **`RenderSettings` 扩展**：新增 `ssao: bool`（默认 `true`）、`ssao_strength: f32`（0..=1.0，默认 0.65，NaN 回 0.65）；`key() -> [u32; 10]` 把 SSAO 开关与强度加入渲染缓存指纹；预设：默认 0.65、电影 0.80、明亮 0.45、干净 0.65。`RasterCtx` 新增 `cam_r / cam_u / cam_f` 把世界法线转到视空间写入法线缓冲；`render_pixels_subset` 新增 `normals` / `ao_w` 两个缓冲，`raster_band` 同步写入。
- **右栏「渲染」页新增「环境光遮蔽（SSAO）」卡**（位于「阴影」与「泛光（Bloom）」之间）：`SSAO` 开 / 关 chip、`强度` `drag_value 0.01` 范围 0–1.0、说明「屏幕空间 12 样本半球 + 3×3 模糊，接触处 / 夹角自然变暗；按像素非自发光权重暗化，发光水晶不受影响」；顶部说明更新为「主光方向阴影（3×3 PCF）→ SSAO 环境光遮蔽 → 曝光 → 泛光 → 暗角 → ACES 色调映射 → sRGB」。`ui.toml` `[render]` 新增 `ssao` / `ssao_strength`，旧档缺字段自动默认。
- **验收**：`cargo test -p editor-core -p ui-kit -p editor-app --offline`：editor-core **47 passed**、ui-kit **3 passed**、editor-app **172 passed / 0 failed / 1 ignored**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测：`render3d::tests::s85_ssao_flat_plane_is_clean_and_near_occluder_darkens`（平面不受遮蔽、近处凸起旁变暗、远处不变、自发光权重 0 不变、强度 0 等价关闭）、`render3d::tests::s85_ssao_toggle_changes_real_scene_pixels_but_keeps_emissive_crystals`（真实 crystal_slice 开关 SSAO 像素明显变化、整体压暗、亮青水晶不被吃掉）；`insp_pages::tests::s83_render_settings_presets_and_sanitize` 补 SSAO 默认 / 夹紧 / 指纹；`persist` 测试过滤 `ssao` 行。实拍 `shots/s85-01-render-ssao.png`（SSAO 开，右栏「环境光遮蔽（SSAO）」卡完整可见，29.3 ms · 83 FPS）、`s85-02-render-ssao-off.png`（同一视角 SSAO 关，23.2 ms · 86 FPS，关 chip 高亮）。
- **边界**：SSAO 为屏幕空间近似（只压几何像素的 HDR，不改变阴影 / 后处理数学）；每帧全分辨率 12 样本 + 3×3 模糊，约增加 6 ms（790×620）；半径 / 样本数 / 质量档未开放给用户调；全局光照 / IBL 仍未做。

## v0.81.0 — 2026-12-24

### 第 84 轮：主光方向阴影（Shadow Map + 3×3 PCF 软阴影）
- **方向光阴影图**（`editor-app/src/render3d.rs` 新增 `ShadowMap`）：沿主光 `KEY_DIR` 正交投影整个场景（世界三角形按光空间 `r/u` 求包围盒，中心 + 6% 余量，1024² 深度缓冲，每 texel 存 `dot(pos, ld)` 最大深度 = 离光最近遮挡物）；纯 CPU，不依赖 GPU 纹理。
- **斜率 bias + PCF**：采样时按像素法线 `n·ld` 算斜率 `bias = texel × (1.25 + 1.8 × slope) + half × 0.0004`（防自阴影 / 阴影痤疮），3×3 邻域平均做软边；只压主光直射（漫反射 + Blinn-Phong 高光），环境光 / 补光 / 背光与自发光不受影响。
- **`RenderSettings` 扩展**：新增 `shadows: bool`（默认开）与 `shadow_strength: f32`（0..=1.0，默认 0.78）；`sanitized()` 夹紧 / NaN 回默认；`key() -> [u32; 8]` 把阴影开关与强度加入渲染缓存指纹；预设：默认 0.78、电影 0.90、明亮 0.55、干净 0.78（均开阴影）。
- **右栏「渲染」页新增「阴影」卡**（位于 曝光与色调 与 泛光 之间）：主光阴影 开 / 关 chip、强度拖拽 0–1.0、说明文字；顶部说明更新为「主光方向阴影（3×3 PCF）→ 曝光 → 泛光 → 暗角 → ACES 色调映射 → sRGB」；`ui.toml` 的 `[render]` 新增 `shadows` / `shadow_strength`，旧档缺字段自动默认开、0.78。
- **验收**：`cargo test -p editor-core -p ui-kit -p editor-app --offline`：editor-core **47 passed**、ui-kit **3 passed**、editor-app **170 passed / 0 failed / 1 ignored**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测：`render3d::tests::s84_shadow_map_occludes_under_blocker_and_avoids_self_shadow`（遮挡板正下方被挡 / 外侧受光 / 顶面不自阴影 / 无遮挡恢复受光 / 空三角返回 None）、`render3d::tests::s84_shadows_toggle_changes_real_scene_pixels`（真实场景开关阴影像素明显变化且整体压暗）；`s83_*` 测试补阴影夹紧与指纹。实拍 `shots/s84-01-render-shadows.png`（电影预设 + 阴影开：塔楼在地面投下清晰阴影，170 三角形 · 23.3 ms · 63 FPS）、`s84-02-render-shadows-off.png`（同一视角阴影关：20.2 ms · 74 FPS，右栏「关」chip 高亮）。
- **边界**：只有主光一盏方向光投影；软边是固定 3×3 PCF（无 PCSS / 接触硬化）；阴影图每帧全场景重建（约 3 ms 开销）；SSAO / 全局光照仍未做。

# 更新日志

## v0.80.0 — 2026-12-24

### 第 83 轮：渲染后处理管线 · 右栏「渲染」页
- **线性 HDR 光栅化 + 后处理管线**（`editor-app/src/render3d.rs`）：软件光栅化不再直接写 sRGB8，改为每像素在线性 HDR f32 缓冲（`w*h*3`，按行带并行）里着色，再由 `post_process(hdr, depth, w, h, settings)` 统一出图：曝光 → 泛光（只取几何像素中线性亮度超过阈值的部分，1/4 分辨率降采样 + 水平/垂直各两次盒式模糊 + 双线性叠加）→ 暗角（平方径向衰减）→ ACES 风格色调映射（可关，关时直接截断到 1）→ sRGB8。
- **`RenderSettings`**：`exposure`(0.25–4.0，默认 1.0)、`tonemap`(默认开)、`bloom`(0–2，默认 0.30)、`bloom_threshold`(0.2–4，默认 1.0)、`vignette`(0–1，默认 0.20)、`bg`(0 透明 / 1 暮色 / 2 夜空)；`sanitized()` 把 NaN / 越界夹回合法范围，`key()` 生成缓存指纹；4 个预设「默认 / 电影 / 明亮 / 干净」，背景「透明 / 暮色 / 夜空」为纵向渐变（不透明时 alpha=255；透明时背景 alpha 保持 0 透出视口网格）。
- **渲染缓存**：`RenderKey` 加入 `settings: [u32; 6]`，改曝光 / 泛光 / 背景 / 预设会立即触发重渲；`SceneRenderer.settings` 为当前设置。
- **场景右栏第 5 个内置页「渲染」**：`SCENE_TABS` 扩为 物体属性 / 引擎约束 / 地图生成 / 素材库 / 渲染（`Icon::Sliders`）；`insp_pages::draw_render_page(ui, theme, &mut RenderSettings) -> bool`：预设 chip、曝光 / 暗角、色调映射 开/关、泛光强度 / 阈值、背景三选一、「恢复默认」+ 说明；`kernel_scene.rs` 三处右栏 `Builtin(4)` 直接编辑 `k.renderer.settings`，旧 demo `scene.rs` 走 `draw_render_page_temp`（egui 临时数据）。
- **设置落盘**：`UiSettings` 增加 `render: RenderSettings`，随 `ui.toml` 保存 / 恢复；旧版 `ui.toml` 缺 `[render]` 自动回默认（色调映射开、透明背景）；读取时 `sanitized()`。
- **验收**：`cargo test -p editor-core -p ui-kit -p editor-app --offline`：editor-core **47 passed**、ui-kit **3 passed**、editor-app **168 passed / 0 failed / 1 ignored**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测：`render3d::tests::s83_postprocess_exposure_tonemap_bloom_bg_and_vignette`、`insp_pages::tests::s83_render_settings_presets_and_sanitize`、`persist::tests::s83_render_settings_roundtrip_and_old_toml_defaults`。实拍 `shots/s83-01-scene-render.png`（渲染页默认参数 + 透明背景）、`s83-02-render-cinematic.png`（点「电影」预设后曝光 1.12 / 暗角 0.42 / 泛光 0.85 / 暮色渐变背景）。
- **边界**：仍是 CPU 软件光栅化，本轮加的是屏幕空间后处理（无阴影 / SSAO / 全局光照 / IBL）；泛光只从带深度的几何像素取亮部；缩略图共用 `SceneRenderer.settings`（测试里用默认值）。

## v0.79.0 — 2026-12-24

### 第 82 轮：v0.78 收尾（地图生成 · 素材库路径登记 · .blend 头解析 · VFX 懒加载）
- **程序化地图生成**：新增 `editor-core/src/mapgen.rs`：`MapStyle { 岛屿 / 大陆 / 山脉 / 群岛 }`、`MapGenParams { seed, size(16..=1024), octaves(1..=8), roughness, sea_level }` + `sanitized()`，值噪声 fbm / ridged 纯函数 `generate()`（同种子同结果）；`MapData::rgba()` 渲成水面 / 浅水 / 沙滩 / 草地 / 森林 / 岩石 / 雪 + 西北光山体阴影；单测 2 个（确定性 + 种子敏感、四风格形状与 RGBA）。
- **场景右栏新增「地图生成」页（第 4 个内置页）**：`SCENE_TABS` 变为 物体属性 / 引擎约束 / 地图生成(Icon::Map) / 素材库；`draw_map_page` 自包含（参数 / 预览纹理 / 统计存 egui 临时数据，编辑器右栏与真实内核场景共用）：四风格 chip、种子 / 尺寸 / 倍频 / 起伏 / 海平面、160 内预览 + 陆地占比 / 高度范围、「换种子」、导出 PNG 到 `数据目录/maps/map_<风格>_<种子>_<尺寸>.png`。
- **后端 CLI 加 `--backend mapgen [种子] [尺寸px] [风格] [out.png]`**：无窗口生成，风格接受 island / continents / mountains / archipelago 或中文名；默认 20261224 / 256 / island；输出尺寸 / 陆地占比 / 高度范围。
- **素材库增加拖放之外的登记入口**：右栏素材库页新增路径输入框 +「登记路径」（支持回车），与拖放共用 `register_scanned()`（扫描 → 去重 → 写 `libraries.toml`），并内联显示成功 / 失败 / 已在列表提示；移除登记也改为页面内自包含。
- **`.blend` 文件头解析**：`assetlib::parse_blend_header()` 读明文 `BLENDER` + 指针宽度（32/64 位）+ 端序 + 版本（405→4.05），并识别 zstd / gzip 包头；`AssetEntry.blend: Option<BlendInfo>`；素材库卡片与 chip tooltip 显示「scene.blend · Blender 4.05 · 64 位 · 小端」；压缩包 / 损坏头不误判；新增单测。
- **GUI 特效库懒加载**：`VfxState::new_lazy()` 启动只带 8 套原生特效，`lib_loaded` + `ensure_lib_loaded()`（幂等）真正进入特效工作区 / 导出 / 打开命令面板 / 选中外部特效（`select(>=8)`、`select_by_key`、`select_by_query`）时才补全 2572 套外部特效；恢复工程仅在 `selected>=8` 或已有片段时全量加载，否则保持懒加载；`vfx_lib::effect_count_hint()` 只数 JSON key（不解析 4.7 MB）供设置页显示总数 2580（单测对齐 `lib().effects.len()`）。
- **特效库规模（诚实边界）**：仍为 2580 套（2547 外部 + 25 着色器 + 8 原生），**没有**用换色 / 换动势 / 复制凑到 1 万+（用户明确要求去重、不要重复）；后续要冲规模只能用独立新素材重新做转换管线。
- **验收**：`cargo test -p editor-core -p ui-kit -p editor-app --offline`：editor-core **47 passed**、ui-kit **3 passed**、editor-app **165 passed / 0 failed / 1 ignored**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测：`mapgen::s82_*` ×2、`assetlib::s82_blend_header_*` ×1、`insp_pages::s82_*` ×2、`vfx::s82_vfx_lazy_*` ×2、`vfx_lib::s82_effect_count_hint_*` ×1。实拍 `shots/s82-01-scene-map.png`、`s82-02-scene-libs.png`、`s82-03-vfx.png`。CLI 实测四风格 PNG 输出（10% / 22% / 55% / 85% 陆地）。
- **边界**：`.blend` 只解析文件头，不读场景内部；地图导出为 PNG 高度/地形上色图（未接入场景地形 mesh）；渲染部分本轮未动（下一步开始）。


## v0.78.0 — 2026-12-24

### 第 81 轮：引擎壳约束 · Blender 风格右栏 · 拖入素材库 · 前后端分离
- **强制前后端分离 / 禁止上帝对象（引擎壳约束）**：新增 `editor-core/src/shell.rs`：`ENGINE_FORCES_FRONT_BACK_SPLIT = true`（引擎壳自身强制前后端分离；游戏工程默认也分离，可关）；`GameRules { front_back_split, forbid_god_objects, max_entity_components=12, max_script_fields=16, lazy_modules }` 随工程 `project.toml` 持久化，旧工程缺字段自动补默认；`check_entity()` 检查实体组件数 / 脚本字段数超限，`sanitize()` 夹紧；`ModuleSpec/MODULES` 声明内核模块 side / Eager·Lazy（scene / vfx / anim / ui / game / assets 按需加载，不必一次全载）。
- **内核可拆分 + 无窗口后端 CLI**：`editor-app --backend <子命令>`（新增 `backend.rs`，不创建窗口）：`help / version / stats / rules / modules / search <词> / import <路径…> / libs / check <名字> <组件数> <字段数>`；`import` 扫描路径并登记到 `libraries.toml`，`check` 违规返回码 1。
- **像 Blender 一样拖入素材库**：新增 `editor-core/src/assetlib.rs`：递归扫描文件夹 / 单文件（跳过 `.git`/`node_modules`/`target`/隐藏项，上限 400 条 / 5 万访问），按扩展名分类 贴图 / 模型 / 特效 / 音频 / 着色器 / Blender(.blend) / 其他，`LibRegistry` 登记去重（Windows 路径忽略大小写）落盘 `libraries.toml`；拖文件夹或文件进窗口即登记（全屏遮罩提示），右栏「素材库」页展示数量 / 体积 / 摘要 / 条目 / 移除；场景资源页同步显示外部素材库摘要；`.blend` 提示导出 GLB 后拖进场景。
- **右栏改成 Blender Properties 风格**：新增 `ui-kit/src/inspector.rs`：左竖排图标页签（物体属性 / 约束 / 素材库 + 底部「＋」新建自定义页，右键删除）、顶部搜索 / 固定图钉、对象名与副标题、可折叠分组外观；场景与特效右栏统一接入；未钉住时切换选中自动回到第 1 页，钉住则保持当前页；自定义页是「键 = 值」列表，可为后续地图生成 / 专业软件面板预留；页签状态随 `ui.toml` 持久化。场景物体属性支持关键词过滤 + 空状态提示。
- **UI 溢出约束**：右键菜单限高（窗口高度内）并改为可滚动列表 + 长文本按宽度截断省略；右栏宽度夹紧到窗口 38%（300–440px），最小 340 / 默认 390（1440 宽）；修掉 egui SidePanel 因内容未撑满把记忆宽度塌到最小值的问题（`ui.set_min_width(ui.available_width())`）；场景属性 / 特效右栏的标题、多选摘要、chip 行改为 `horizontal_wrapped`，小窗口自动换行不撑出界面；自定义页说明自动换行。
- **验收**：`cargo test -p editor-core -p ui-kit -p editor-app --offline`：editor-core 44、ui-kit 3、editor-app **160 passed / 0 failed / 1 ignored**；`cargo check -p editor-app --tests --offline` 0 warning。新增单测：`shell::tests::s81_*`（4）、`assetlib::tests::s81_*`（4）、`inspector::tests::s81_*`（3）、`insp_pages::tests::s81_*`（3）、`cmd::tests::s81_elide_text_*`（1）、`backend::tests::s81_*`（1）；实拍 `shots/s81-04..07`。
- **边界**：地图生成软件只做了自定义页 / 可扩展右栏预留，未内置专门生成器；Blender 兼容为右栏布局、拖拽素材库与 `.blend` 识别，不解析 `.blend` 内部数据；内核按需加载目前是模块清单 + 后端 CLI 按需加载（未把 GUI 的 VFX 大库拆成延迟加载）。

## v0.77.0 — 2026-12-24

### 第 80 轮：Godot / Unity / UE5 特效转换接入（+43 套）
- **新转换管线** `editor-ui/scripts/vfx-build/build_engine_effects.py`（可重复运行，覆盖前人备份在 `D:\tmp\vfx_pack\pre_engine_backup`）：
  - **Godot 4**（GODOT-VFX-LIBRARY，MIT）：解析 `.tscn` 的 CPUParticles2D / GPUParticles2D、ParticleProcessMaterial、Curve、Gradient、CanvasItemMaterial，30 套场景逐节点转粒子层 → **30 套**（闪电链保留 6 个可单独拆分的链段，其余单层；贴图 4 张原图 + 2 张程序 soft dot/ring）。
  - **Unity**（Particle-System-Unity，Apache-2.0）：解析 C# 粒子参数（maxParticles / startLifetime / startSize / startSpeed / 发射形状 / 颜色渐变）+ 材质 `_MainTex` → 8 张粒子贴图和 **8 套**单层特效。
  - **UE5 Niagara**（DreamFX，MIT 文本 DSL）：解析 `.dfs` 的 System / Properties / Emitter / SpawnBurst / SpawnRate / InitializeParticle / AddVelocityInCone / GravityForce / Drag / ScaleSpriteSize(FloatCurve) / HLSL 颜色 → **5 套**（含 4 张程序火花 / 烟团 / 光点 / 光环贴图）。
- **分类接入**：来源编号 `source` 8=Godot、9=Unity、10=UE；新增自动分类「Godot」「Unity」「UE」（默认分类与老用户分类文件自动补齐，自动分类名豁免 4 字截断）；来源标签、搜索词（godot / unity / ue / unreal / niagara / u3d）、设置页库统计行同步。
- **库规模**：贴图 2,014 → **2,032** 张（+18，全部 RGBA PNG 压进 sheets.bin）；外部特效 2,504 → **2,547** 套；加 25 套着色器 + 8 套原生 = **2,580 套**。
- **验收**：`cargo test -p editor-app --offline` **155 passed / 0 failed / 1 ignored**；`cargo check -p editor-app --tests --offline` 0 warning；单测覆盖三引擎数量（30 / 8 / 5，共 43）、分类计数 / 归属互斥、来源搜索词与老分类文件补齐。

## v0.76.0 — 2026-12-24

### 第 79 轮：换贴图支持度扩展（序列帧图集 / GIF / JPG / WebP / BMP / TGA）
- **换贴图不再只限单张 PNG**：`editor-app/Cargo.toml` 的 image features 扩为 `png / jpeg / webp / gif / bmp / tga`，`apply_tex_override_to_target` 用 `image::guess_format` 校验，错误文案列出全部支持格式；右键菜单改「换贴图（PNG / JPG / GIF / 序列帧）…」。
- **序列帧图集**：`VfxClipDoc.tex_sheet: TexSheetCfg { cols, rows, fps, frames }`（列 / 行 1–32、fps 0–60、frames 0..=cols×rows）；右栏「组件贴图」新增「序列帧 [列] × [行] 帧率 [fps]」+ 预设 chip「1×1 整张 / 2×2 / 4×4 / 8×8」（点预设默认 12 fps）；渲染按 fps 行优先切格逐帧播放，0 fps 停第 0 帧；换图 / 还原时复位图集。
- **GIF 动图**：`GifDecoder` 读各帧延时循环播放，最多 120 帧；静态图最长边 > 2048 自动缩小。多帧贴图缓存 `vfx_custom_override_tex_v2`（path|size|mtime|blend，12 条上限）。
- **落盘 / 撤销**：`tex_sheet` 随 `project.toml` 保存，改列 / 行 / 帧率 / 帧数支持 Ctrl+Z / Ctrl+Shift+Z。
- **真机验证**：4×4 序列帧图集 12 fps 逐帧播放 + 重启回读（`shots/s79-sheet-*.png`）、GIF 多帧动画（`shots/s79-gif-*.png`）、JPG 静态（`shots/s79-jpg-full.png`）；单测 `s79_tex_formats_sheet_persist_undo_and_reset`、`s79_sheet_frame_uv_and_gif_timing`。

## v0.75.0 — 2026-12-24

### 顶栏正中显示版本号 `00.075.0`
- 顶栏正中新增等宽小字版本号，主版本补到 2 位、次版本补到 3 位（`0.75.0` → `00.075.0`；后续 `0.76.0` → `00.076.0`），由 `CARGO_PKG_VERSION` 实时生成；只在顶栏中间绘制，不占按钮位置、不影响任意工作区（场景 / 特效 / 动画）。单测 `center_version_text_zero_pads_major_and_minor`；153 passed；实拍 `shots/s79-01-topbar-version.png`。

### 第 78 轮：换贴图（PNG 文件级材质替换）
- **给整套特效或单个拆出来的组件换一张 PNG 贴图**：视口右键菜单新增「换贴图（PNG）…」，右栏「位置与大小 → 组件贴图」也新增「换贴图… / 还原原贴图」。输入 PNG 路径（支持粘贴），校验格式 / 尺寸 / 解码后替换当前组件原材质；不再被「只有 UV 裁切 + 调色」限制。
- **作用对象**：选中某个组件片段 → 只换这一层；没选中且当前特效只有 1 个整套片段 → 换整套；已拆成 8 层又没选中 → 提示先在时间线选一个组件（避免同一张图叠 8 次）。整套换贴图后拆层，子片段不复制同一张图。
- **渲染**：保持 PNG 原色与宽高比，居中适配到组件占地范围；透明底正常合成；贴地类（法阵 / 地面序列帧）按地面透视铺放，其余画成面向相机的立牌。仍沿用位置 / 缩放 / 旋转、内容拆分裁切、亮度 / 淡入淡出 / 强度关键帧、混合模式、时间线速度与导出（GIF / PNG / 视频）。颜色滑块与高光不再改写自定义贴图原色。
- **性能 / 缓存**：贴图按「路径 + 文件大小 + 修改时间 + 混合模式」缓存；最长边 > 2048 自动等比缩小后再上传；缓存上限 24 条，超出清空重载。
- **落盘 / 撤销**：`VfxClipDoc.tex_override` 落入 `project.toml`，旧工程缺字段自动补空；Ctrl+Z / Ctrl+Shift+Z 可撤销 / 重做换贴图与还原原贴图；「还原原贴图」一键恢复原材质。
- **着色器**：实时 GLSL 特效没有贴图，右键菜单不显示「换贴图」，右栏提示「实时着色器由 GLSL 现算，没有贴图可换」。
- **真机验证**（release exe，隔离 `EDITOR_DATA_DIR`，1440×900，7 张 `shots/s78-*.png`）：火焰整套 → 自定义透明 PNG 正常显示；保存 → 不挂开发钩子重启后仍保留；换贴图后再内容拆分只留右半；拆 8 层后只选「体积火团」一层换贴图，其余 7 层原材质仍在；右栏显示「组件贴图 自定义：xxx.png / 还原原贴图」；输入不存在的路径 / 非 PNG 会在弹窗内报错。
- **验收**：`cargo test -p editor-app --offline` **152 passed / 0 failed / 1 ignored**（新增 `s78_tex_override_targets_undo_persist_and_split_safe`）；`cargo check -p editor-app --tests --offline` 0 warning；版本 `0.75.0`，桌面 `引擎编辑器.exe` 与 `dist/TRIT-Editor-0.75.0-Setup.exe` / ZIP 已更新。
- 边界：换贴图是**单张静态 PNG 替代该片段材质**（不解析序列帧图集 / GIF 动画）；非 PNG（JPG 等）暂不支持。

## v0.74.2 — 2026-12-24

### 第 77 轮审计：导出干净帧 + 内容拆分缩略图精确高亮
- **导出 GIF / PNG / 视频帧里不再烙进顶部 Toast**：导出整窗截图裁视口，顶部居中的「开始导出：共 29 帧（24 fps）」会被一起截进每一帧。现在 `Workspace::Vfx` 导出进行中不绘制 Toast（进度与结果仍由导出面板显示），导出的 GIF 帧只含合成画面。
- **右栏内容拆分小图按真实 UV 矩形精确高亮**：原来按 2×2 象限整格点亮，连续切到 `左25–50%` 时仍把整个左上格点亮，和文字标签对不上。现在保留 2×2 参考网格，叠加真实保留区域矩形（四分之一显示为一条窄竖条），文案 `高亮格` 改为 `高亮区域`。
- **真机回归**（release exe，隔离 `EDITOR_DATA_DIR`）：裁切后切特效自动回到「整张」；整套裁切再拆 8 层每层继承裁切；单选图层 / 多选 2 段裁切；Ctrl+Z 撤销 → 顶栏回「整张」、Ctrl+Shift+Z 重做 → 回「左半」；保存重启后裁切保留；着色器特效内容拆分生效；隔离组件后切到雷电无过滤残留；裁切后落在裁切区的右键菜单只剩「内容拆分 · 火焰」5 项；GIF 导出（821×544 · 29 帧 · 24 fps）复抽帧确认无 Toast。
- 验收：`cargo test -p editor-app --offline` **151 passed / 0 failed / 1 ignored**；`cargo check -p editor-app --tests --offline` 0 warning；版本 `0.74.2`，桌面 `引擎编辑器.exe` 与 `dist/TRIT-Editor-0.74.2-Setup.exe` / ZIP 已更新。
- 能力边界不变：特效贴图文件级替换（给单个组件换另一张 PNG 贴图）尚未实现，材质调整仍为 UV 裁切 + 颜色 / 混合模式 / 高光参数。

## v0.74.1 — 2026-12-24

### 内容拆分深水区实测与修复
- **只保留单个组件后，恢复入口现在随时可见**：隐藏 / 孤立层后，视口顶部工具条常驻橙色「显示全部组件」chip；视口右键菜单首项同步出现「显示全部组件（恢复隐藏的层）」；Esc 仍然有效。Toast 改为「点顶部『显示全部组件』或按 Esc 恢复」，不再提示一个普通状态下看不到的按钮。
- **连续对半切不再误报标签**：在左半基础上再切右半（实际只剩 25%–50%）时，顶部 chip / 时间线角标 / 右栏卡片 / Toast 统一显示 `左25–50%`，不再一律叫「左半」；Toast 变为「只留右半 → 左25–50%」。
- **真机全链路复核**（隔离 `EDITOR_DATA_DIR`，9 张 fresh 截图入库 `editor-ui/shots/s76-*.png`）：
  - 右键特效菜单直接点「内容拆分 · 只留左半」生效；再在菜单里切到右半得到四分之一块，标签 `左25–50%`。
  - 「还原整张材质」三条入口全部实测：顶栏 `内容拆分` 下拉、视口右键菜单、右栏「位置与大小 → 内容拆分」按钮。
  - 「只保留此组件」隔离后，用顶部「显示全部组件」chip / 视口右键首项 / Esc 三种方式恢复全部图层。
  - 「导入模型…」用 `actor_casual_cc0.glb`（11,660 顶点 / 5,776 三角形）替换舞台建模成功，舞台自动切「自定义」、重启后仍保持；切换到魔法阵特效可看到自定义人物站在法阵中央；舞台下拉可随时切回灰模人偶 / 球体 / 平面 / 空舞台 / 半透明。
- **能力边界（如实说明）**：本轮补齐了「材质裁半 / 反复对半 / 还原」「只保留某组件」「替换舞台建模」；特效贴图文件级的直接替换（给某个组件换另一张 PNG 贴图）尚未实现，目前材质调整是 UV 裁切 + 颜色 / 混合模式 / 高光参数。
- 验收：`cargo test -p editor-app --offline` **149 passed / 0 failed / 1 ignored**（含新增的「显示全部组件」菜单断言、四分之一标签断言）；`cargo check -p editor-app --tests --offline` 0 warning；版本 `0.74.1`，桌面 `引擎编辑器.exe` 与 `dist/TRIT-Editor-0.74.1-Setup.exe` / ZIP 已更新。

## v0.74.0 — 2026-12-24

### 新增
- **视频导出**：特效导出面板新增 **MP4（H.264）** 和 **WebM（VP9）**，通过 FFmpeg 管道逐帧编码；支持分辨率预设（视口原尺寸 / 1080p / 720p / 竖屏 1080×1920 / 方形 1080×1080）、帧率（12 / 24 / 30 fps）与码率（4 / 8 / 16 / 30 Mbps），支持自定义 FFmpeg 路径与自动检测（PATH / 程序同目录 / tools 目录）；取消导出会中止管道并删除半成品。
- **版本与发布**：窗口标题与版本号显示 `TRIT 引擎编辑器 v0.74.0`；新增 `VERSION`、`CHANGELOG.md`、`scripts/package-editor.ps1`（发布目录 + ZIP + 单文件 `Setup.exe`）、`scripts/update-desktop.ps1` 与根目录 `更新桌面编辑器.cmd`。
- **性能观测**：`TRIT_PERF_LOG=1` 输出特效库首次解析耗时（套数 / 纹理数 / 组件数）与编辑器初始化总耗时。

### 整理与验证
- 仓库文件整理：根 README 重写、旧版说明归档 `docs/LEGACY-trit-window.md`，历史截图归档 `editor-ui/shots/archive/`，新增 `.gitignore` 规则。
- **主界面真机回归**（隔离 `EDITOR_DATA_DIR`，14 张 fresh 截图入库 `editor-ui/shots/s74-*.png`）：默认态；视口空白点击不误选；空格+左键平移 / 中键平移 / 右键旋转均只动相机、不移动特效、不弹右键菜单；特效本体拖动、缩放手柄（×2.40）、旋转手柄（+17°）生效并回写右栏；内容拆分为 8 个独立图层；时间线刻度尺拖动播放头。验收命令 `cargo test -p editor-app --offline`：**149 passed / 1 ignored**。
- **视频导出真机验证**：界面点击导出 MP4 1920×1080 / 12 fps / 6 帧 / 8 Mbps，`ffprobe` 确认 h264、1920×1080、12 fps、约 7.93 Mbps；界面导出 WebM 1280×720 / 12 fps / 4 帧 / 4 Mbps，`ffprobe` 确认 vp9、1280×720、12 fps。
- **打包验证**：`scripts/package-editor.ps1` 生成发布目录、ZIP 与单文件 `TRIT-Editor-0.74.0-Setup.exe`（IExpress，内置 FFmpeg）；安装脚本在临时目录实测安装/卸载通过，`Setup.exe` 以测试目标目录实跑安装退出码 0、文件完整。
- **性能与体积实测**（详见 [`docs/PERF-v0.74.0.md`](docs/PERF-v0.74.0.md)）：释放版 `vfx_lib::build` **58.6 ms**，编辑器总启动 **326.0 ms**；空闲 WorkingSet **166.6 MB** / Private **163.4 MB**，界面状态栏 128 MB · 60 FPS；新数据目录滚轮 120 格后列表正常滚动到底部条目、FPS 60。释放版 exe 原始 168.7 MB，剥离 PE 符号表省 **7.3 MB**（4.3%），已接入打包与桌面更新脚本。
- **规模口径纠正**：特效库实际为外部素材 2,504 套 + 实时 GLSL 着色器 25 套 = 2,529 套，加内置 8 套共 **2,537 套**；此前记录中的 11,157 套为错误/过期数字，已按实测修正。

## v0.73.0 — 2026-12-24

- 新增 25 套实时 GLSL 着色器特效与独立「着色器」分类，视口与缩略图实时绘制，右栏提供强度 / 细节 / 扭曲参数。
- 特效库接入外部库 2,504 套 + 25 套着色器 + 8 套内置，共 2,537 套；着色器分类与搜索词接入。

## 更早版本

- §1–§72 的逐轮记录见 [`editor-ui/README.md`](editor-ui/README.md)。