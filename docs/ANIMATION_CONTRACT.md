# TRIT Animation Sequencer — JSON Contract (`trit-animation 1`)

`trit-studio` 宿主进程的底部「动画组 Animation Sequencer」与 `trit-studio-viewport` 独立视口进程共用这套时间线模型（`trit-window/src/animation_sequence.rs`）。保存/读取按钮与 `Ctrl+S` / `Ctrl+O` 读写：

```
assets/animations/studio_sequence.motion.json
```

启动时若该文件存在会自动读取并严格校验；校验失败则保留默认演示时间线并在视口标题栏显示错误。

## 1. 顶层文档

```json
{
  "schema": "trit-animation 1",
  "sequence": {
    "fps": 30,
    "duration_s": 8.0,
    "playhead_s": 0.0,
    "playing": false,
    "looped": true,
    "speed": 1.0,
    "selected_clip": 1,
    "tracks": []
  }
}
```

| 字段 | 范围/说明 |
| --- | --- |
| `schema` | 必须为 `"trit-animation 1"` |
| `fps` | `1..=120` |
| `duration_s` | `1.0..=600.0` 秒 |
| `playhead_s` | 有限值，读取时夹到 `0..=duration_s` |
| `playing` | 读取时强制为 `false` |
| `looped` | 播放到结尾是否回到 0 |
| `speed` | `0.25..=4.0` |
| `selected_clip` | 可选剪辑 id；不存在时清空 |
| `tracks` | 最多 8 条轨道，每条最多 32 个剪辑 |

`next_id` 不落盘：读取时按所有轨道/剪辑 id 最大值 + 1 重新生成，保证继续复制/追加剪辑不会撞 id。

## 2. 轨道 `tracks[]`

```json
{
  "id": 4,
  "name": "角色骨骼 · SentinelSway",
  "kind": "skeleton",
  "actor_id": 1,
  "clips": []
}
```

`kind`：`skeleton` / `transform` / `camera` / `audio` / `video`（snake_case）。轨道 id 必须非 0 且全局唯一；同一轨道内剪辑按 `start_s` 排序并保证 `start_s + duration_s <= duration_s + 1e-3`；轨道类型与剪辑 `type` 必须匹配（`audio` 轨只能放 `audio` 剪辑、`video` 轨只能放 `video` 剪辑，其余同理）。

## 3. 剪辑 `clips[]`

公共字段：`id`（非 0 且全局唯一）、`name`、`start_s >= 0`、`duration_s > 0`、`kind`（带 `type` 标签）、可选 `fade_curve`（`linear` 默认 / `smooth` / `ease_in` / `ease_out`；省略或 `linear` 时不写盘，旧文件按 `linear` 加载）。`fade_curve` 属于**后段（进入）剪辑**，决定它与前段剪辑重叠时的交叉混合斜坡形状。

### 3.1 `skeleton`（驱动 GPU 蒙皮的 clip 0 时间，支持最多 4 段姿态混合与源偏移）

```json
{
  "id": 1,
  "name": "SentinelSway · 1",
  "start_s": 0.0,
  "duration_s": 1.8,
  "kind": {
    "type": "skeleton",
    "actor_id": 1,
    "clip_name": "SentinelSway",
    "source_duration_s": 2.0,
    "source_in_s": 0.0
  }
}
```

- 激活时宿主计算 `local = (source_in_s + playhead - start_s) mod source_duration_s`，通过 `Sync.anim_time_s` 发给视口进程并驱动 `backend.set_animation_time`；`source_in_s` 可选（默认 `0`），必须满足 `0 <= source_in_s < source_duration_s`，由滑移剪辑修改。
- 同 actor 有多个骨骼片段在播放头处重叠时，宿主 `sample().skeleton_blend` 报告最多 **4 段**姿态：按归一化权重降序排列（权重接近 1e-4 以内时较早片段保持在前，主导片段为 A），超过 4 段截断为前 4 段并重新归一化（`poses[..pose_count]` 权重和为 1），`skeleton` 加权时钟同样按保留姿态归一化；旧字段 `clip_a/clip_b/time_a_s/time_b_s/weight_b` 继续镜像前两段摘要（`weight_b` 为第二段归一化权重）。
- 宿主经协议 `Sync.anim_blend = { actor_id, time_a_s, time_b_s, weight_b, times_s?, weights? }` 下发：2 段混合及旧版消息省略 `times_s/weights`（回退 A/B 两槽）；3–4 段混合携带等长 `times_s/weights`（`MAX_VIEWPORT_POSE_SLOTS = 4`，`ViewportAnimBlend::pose_slots()` 补齐四槽）。视口调用 `SceneWgpuBackend::set_pose_mixes(&[PoseMix { entity_id, times_s: [f32;4], weights: [f32;4] }])`（旧 `PoseBlend/set_pose_blends` 保留并转换为 4 槽）。
- 引擎 `lssmj-scene-wgpu`：`MAX_SKIN_POSE_GROUPS = 8` 组四时钟 key，每组上传 4 份调色板（缓冲 `8 × 4 × joint_count` 矩阵，重复时钟复用上一槽），`ModelInstance`/`GpuModelInstance` 80 字节（`pose_times/pose_weights`，GPU location 10 `vec4<u32>` 基索引 + location 11 `vec4<f32>` 归一化权重）；主通道与 CSM 阴影蒙皮按 `normalized_sum(weights[i] * LBS(pose_i))` 逐顶点混合矩阵后再变换位置/法线/切线。`sanitize_pose_mix` 将非有限时钟变 0、非有限/负权重丢弃、压缩有效槽并归一化，全零权重退化为首时钟单姿态。
- `Sync.anim_blend` 缺省（`None`）时保持单 clip 采样；骨架轨重叠带胶囊在 3 段及以上激活时显示 `姿态混合·<曲线> N 段姿态`（过窄回退 `N 段`）。
- 上限：剪辑 `duration_s` 不能超过 `source_duration_s`（右边缘裁剪规则）；`actor_id > 0`，`source_duration_s > 0`。
- 无关键帧（`key_times()` 为空）；在时间线上画成循环波形条（滑移后波形相位随 `source_in_s` 移动并显示 `源 +x.xxs` 徽标）。

### 3.2 `transform`（演员位置/朝向/缩放关键帧）

```json
{
  "id": 5,
  "name": "主角移动/弹跳",
  "start_s": 0.4,
  "duration_s": 5.2,
  "kind": {
    "type": "transform",
    "actor_id": 1,
    "keys": [
      { "time_s": 0.0, "position_mm": [0.0, 1600.0, -6800.0], "yaw_deg": -18.0, "scale": 1.5 },
      { "time_s": 1.3, "position_mm": [0.0, 1880.0, -6800.0], "yaw_deg": 6.0, "scale": 1.68 }
    ]
  }
}
```

- `keys[].time_s` 为剪辑内局部时间，必须非降序且位于 `0..=duration_s`。
- 采样：首帧前夹取首帧、末帧后夹取末帧；每对相邻关键帧按左键的 `interp`（`linear` 默认 / `stepped` / `ease` / `bezier` / `auto_clamped`）逐频道插值，激活时宿主按交叉混合权重合成后更新 `StudioState` 演员变换并通过 `Sync` 下发视口。
- 可选曲线字段（省略时等价旧版全部直线）：`interp` 为 `linear|stepped|ease|bezier|auto_clamped`（默认 `linear`，直线段）；`handles` 为 5 个频道 `[in_t, in_v, out_t, out_v]`（频道顺序 `x,y,z,yaw,scale`），`in_t/out_t` 为相对关键帧的时间距离（秒，0 表示自动平切线 `segment_span/3`），`in_v/out_v` 为相对关键帧值的偏移；采样时以三次贝塞尔求解。`stepped` 保持左键值，`ease` 为 smoothstep；`auto_clamped` 忽略 `handles`，按 Fritsch–Carlson 单调三次 Hermite 计算（端点与局部极值斜率为 0，其余为相邻差商加权调和平均），保证段内无过冲；曲线编辑器为其绘制琥珀色不可拖拽派生手柄。写入/校验要求所有手柄数值有限，负时间夹到 0。
- 曲线模板：`CurveTemplate { Linear, Smooth, EaseOut, Bounce, Stepped, AutoClamped }` 由 `apply_curve_template(clip_id, channel, key_indices, template)` 应用到指定键（空列表 = 全部键）；`Linear/Smooth/Stepped/AutoClamped` 写对应 `interp` 并清空该频道手柄；`EaseOut` 写 `interp=bezier` 且每段出手柄 `(0.35·span, 0.85·dv)`、入手柄 `(0.35·span, 0)`；`Bounce` 写 `interp=bezier` 且出手柄 `(span/3, 2·dv)`、入手柄 `(span/3, 0.5·dv)`（允许过冲）。模板选择仅存在于界面/AI 调用，不写入 JSON。
- 时间线上片段内画高度曲线条，关键帧显示为菱形/十字标记；拖动关键帧限制在相邻关键帧之间。

### 3.3 `camera`（轨道相机关键帧）

```json
{
  "id": 8,
  "name": "环绕镜头 Orbit",
  "start_s": 0.0,
  "duration_s": 8.0,
  "kind": {
    "type": "camera",
    "keys": [
      {
        "time_s": 0.0,
        "camera": {
          "target_mm": [0.0, 1600.0, -6800.0],
          "yaw_deg": 0.0,
          "pitch_deg": 0.0,
          "distance_mm": 5200.0
        }
      }
    ]
  }
}
```

- 关键帧时间约束同上；`camera.target_mm`、角度、`distance_mm(>0)` 必须有限。
- 可选曲线字段结构同 transform，但 `handles` 为 6 个频道（`target x/y/z, yaw, pitch, distance`）；`interp`/`handles` 缺省为直线，`interp` 同样支持 `auto_clamped` 与曲线模板。
- 激活时宿主更新 `OrbitCamera`；视口自由环绕产生的 `CameraChanged` 在宿主被接收并回写 `StudioState`。

### 3.4 `audio`（音频波形轨道剪辑）

```json
{
  "id": 12,
  "name": "sentinel_hum",
  "start_s": 0.25,
  "duration_s": 1.0,
  "kind": {
    "type": "audio",
    "clip_name": "sentinel_hum",
    "source_duration_s": 1.0,
    "source_in_s": 0.0
  }
}
```

- `audio` 轨只承载 `audio` 剪辑（无 `actor_id`、无关键帧/频道）；`clip_name` 非空且长度 ≤64，`source_duration_s` 有限且 >0，`source_in_s` 默认 0 且 `0 <= source_in_s < source_duration_s`。
- 采样 `sample()` 不读取音频轨（不影响 3D 骨架/变换/镜头采样）；宿主 `+音频` 按钮（或 MCP `timeline.add_audio_clip`）首次使用时创建 `音频波形 · Audio` 轨并按 `start_s` 0.05s 吸附、`duration_s <= duration_s` 夹取添加；旋转裁剪、波纹（单轨/全轨）、滚动接缝、滑移、滑动、分割（右段 `source_in_s = (source_in_s + local) mod source_duration_s` 续接）、复制、删除、波纹删除与严格 JSON 校验均与 `skeleton` 的源偏移语义一致。
- 时间线按 `slice_audio::waveform_peaks(clip_name)` 的 160 段归一化包络绘制真实波形（未知 clip_name 回退合成波形），滑移后相位随 `source_in_s` 偏移并显示 `源 +x.xxs` 徽标。音频轨仅用于时间线媒体编辑/展示，不驱动 3D 采样，也不会在宿主自动发声（真实设备输出只在游戏窗口 `DeviceAudio`）。

### 3.5 `video`（视频胶片轨道剪辑）

```json
{
  "id": 31,
  "name": "sentinel_scan",
  "start_s": 0.5,
  "duration_s": 2.0,
  "kind": {
    "type": "video",
    "clip_name": "sentinel_scan",
    "source_duration_s": 2.0,
    "source_in_s": 0.0
  }
}
```

- `video` 轨只承载 `video` 剪辑（无 `actor_id`、无关键帧/频道）；`clip_name` 有限长度 ≤64（引用宿主 `VideoLibrary` 的素材 id，如 `sentinel_scan`/`orbit`/`pulse_grid`/`sentinel_demo`），`source_duration_s > 0`，`source_in_s` 默认 0 且 `0 <= source_in_s < source_duration_s`。
- 采样 `sample()` 完全不读取视频轨（不影响 3D 骨架/变换/镜头）；宿主 `+视频` 按钮（或 MCP `timeline.add_video_clip`、拖放导入）首次使用时创建 `视频 · Video` 轨并按起点 0.05s 吸附、`duration_s <= timeline.duration_s` 夹取添加；裁剪、波纹（单轨/全轨）、滚动、滑移、滑动、分割（右段 `source_in = (source_in + local) mod source_duration`）、复制、删除、波纹删除、撤销与严格 JSON 校验与 `skeleton`/`audio` 的源偏移语义一致。
- 时间线在剪辑下半部绘制**真实解码胶片缩略图**：按 `source_in_s + u * clip.duration_s` 环绕映射到素材帧号（`VideoAsset::timeline_frame_index`），以 `thumbnail_fill` 缓存图生成 1–8 格 `UiImage`；素材缺失时保留可编辑的斜纹占位；`source_in_s > 0` 时显示 `源 +x.xxs` 徽标。视频帧仅供时间线/展馆 UI 预览，不进入 3D 场景渲染。

## 4. 编辑语义

- **多 clip 交叉混合（同轨道重叠，非线性曲线）**：同一轨道允许片段重叠；播放头位于重叠区间 `[next.start_s, min(prev.end_s, next.end_s)]` 时，后段（进入）片段在重叠内进度 `u = (t - next.start_s)/span`，其 `fade_curve` 同时决定两侧斜坡：后段权重乘 `curve(u)`，前段权重乘 `curve(1 - u)`；多段重叠时每个片段再归一化（权重和为 1）。曲线：`linear`（`u`，默认）、`smooth`（`u²(3-2u)`）、`ease_in`（`u²`，前段保持更久）、`ease_out`（`1-(1-u)²`，后段更快到达）。`transform` 按权重线性混合位置/朝向/缩放（同角色多段及跨轨道累加后按角色归一化）；`camera` 按权重混合目标/朝向/俯仰/距离；`skeleton` 取权重最高的最多 4 个片段（权重接近时较早片段在前，超过 4 段截断并重新归一化），经上述四槽 GPU 姿态混合采样（A/B 摘要字段仍取前两段）。宿主 `clip_blend_weight(clip_id)` 返回当前播放头下该 clip 的归一化权重（未混合时 `None`），`clip_fade_target(clip_id)` 返回拥有该过渡曲线的剪辑（有重叠前段时为自身，否则为最早的后续重叠片段）；选中存在重叠的剪辑时第二行显示 `混合 <曲线>` 按钮，每次点击按 `直线 → 平滑 → 缓入 → 缓出 → 直线` 循环并记一步撤销。时间线在重叠区画交叉混合带与权重胶囊：骨架轨道 2 段时显示 `姿态混合·<曲线> A xx% ⇄ B xx%`、3 段及以上显示 `姿态混合·<曲线> N 段姿态`（过窄回退 `N 段`），其它轨道显示 `交叉混合·<曲线> A xx% ⇄ B xx%`；胶囊过窄时依次回退为短标签/小字号，不越界。
- **曲线编辑器（Graph Editor）**：时间线第二行 `曲线` 按钮在轨道视图与曲线视图间切换。曲线视图显示选中 transform/camera 片段的单个频道（频道条 + 插值模式条 + 关键帧点 + 曲线折线/贝塞尔手柄），`直线` 为默认插值（相邻点为直线段）。点击曲线点选中（`Shift` 多选，选中金色高亮），拖动点同时修改时间与数值（时间使用下述吸附逻辑，数值按频道范围夹取：缩放 0.05..16、镜头俯仰 -88..88、距离 200..30000）；`直线/阶梯/缓动/贝塞尔/钳制` 模式按钮作用于所有已选关键帧；`贝塞尔` 模式下选中键显示蓝色入/出手柄，拖动可修改该频道切线（时间限制在相邻关键帧之间）；`钳制` 为自动钳制单调三次 Hermite，选中键显示琥珀色不可拖拽派生手柄；模式条后的 `模板 <名称>` 芯片循环 `线性→平滑→缓出→弹跳→阶梯→钳制` 并对选中键（无选中键时为全部键）调用 `apply_curve_template`。每次点拖动/手柄拖动/模式切换/模板应用各记一步撤销；`interp`/`handles` 写入 JSON，其余曲线视图状态（当前频道/视图缩放/模板选择）不写入。

- **播放/暂停/回零/循环/倍速**：`Space` 或时间线按钮；`|<` 回零。播放时 `playhead_s` 推进并因 `looped` 取模。
- **Scrub**：点击或拖动时间尺 → `seek()` 暂停并更新播放头；空白轨道单击（不拖动）也定位播放头；同步采样到演员/相机/骨骼时钟。空白轨道拖动改为框选。
- **移动剪辑**：拖动片段主体，0.05s 吸附，限制在 `0..=duration_s - clip.duration_s`。
- **裁剪剪辑**：拖片段右边缘 7px 内；最短 0.2s，`skeleton` 上限为 `source_duration_s`，其余上限为可用时间线长度。`transform` / `camera` 裁剪后丢弃超出新时长的关键帧，并在新右端补一个采样边界关键帧（保持片段有效 JSON 与连续运动）。
- **波纹 / 滚动 / 滑移 / 滑动剪辑工具**：时间线第二行 `波纹 / 滚动 / 滑移 / 滑动` 为互斥工具（40s 宽，再次点击或选择其它工具回到普通；`edit_tool` 为宿主 UI 状态，不写入 JSON）。① **波纹（Ripple）**：`波纹` 激活时拖动片段右边缘会执行波纹裁剪——在保持片段上限与最短 0.2s 的同时，把同轨道后续所有片段整体平移与时长变化相同的 delta（保持间隙；增长时夹取到最后片段不越过时间线末尾）；**Shift + 拖动右边缘**改为全轨波纹：`ripple_trim_clip_all_tracks` 同时平移其它轨道中起点 ≥ 被编辑片段旧结束点的全部片段（增长受时间线末尾与 follower 末端夹取，缩短受 follower 起点夹取），状态显示 `波纹剪辑 · 全轨 结束 x.xxs (±d.dds)`，普通模式状态 `波纹剪辑 · 结束 x.xxs (±d.dds)`（提示含 Shift 联动全轨），右边缘把手变青色。② **滚动（Roll）**：`滚动` 激活时，同轨道两条相邻且首尾相接（`|left.end - right.start| <= 0.02s`）的片段接缝处绘制青色竖线与白色菱形手柄；拖动接缝使左片段时长与右片段起点/时长同步变化（两者最短 0.2s，左片段不超来源上限），右片段内容保持时间线对齐——`skeleton`/`audio` 右片段 `source_in_s = (source_in_s + delta) mod source_duration_s`，`transform` / `camera` 右片段按新入点重定基（采样旧局部 `delta` 为 0 时刻边界键、其后关键帧左移、丢弃入点之前的关键帧）。状态显示 `滚动剪辑 · 接缝 x.xxs (±d.dds)`。③ **滑移（Slip）**：`滑移` 激活时拖动片段主体（右边缘 7px 仍为普通裁剪）不改变片段起止与时长，只移动源内容：`skeleton`/`audio` 以 `source_in_s = (source_in_s - delta) mod source_duration_s` 环绕偏移（波形相位随动并显示 `源 +x.xxs` 徽标）；`transform` / `camera` 在尾部存在余量（末键早于片段末尾）时把关键帧整体右移并在 0 处补首值边界键，无余量时返回 0（不产生撤销步）。状态显示 `滑移剪辑 · 源偏移 x.xxs (±d.dds)` 或 `滑移剪辑 · 内容 ±d.dds`。④ **滑动（Slide）**：`滑动` 激活时拖动片段主体，要求前后相邻片段都紧贴（≤0.02s）：`delta` 同步加到左邻时长、当前片段起点、右邻起点并减去右邻时长；左邻最长由其来源/时间线决定、右邻最短 0.2s 且受来源上限约束（`skeleton`/`audio` 下限为 `next.duration - next_max`）；右邻 `skeleton`/`audio` 以 `source_in_s = (source_in_s + delta) mod source_duration_s` 保持时间线内容锚定，`transform`/`camera` 按新入点左移重定基并补 0 时刻边界键。状态显示 `滑动剪辑 · 起点 x.xxs (±d.dds)`；无紧贴邻居提示 `需要前后紧贴的相邻片段`，到边界提示 `相邻剪辑已到源长度边界`。四种工具拖动均在首次实际移动时记一步撤销。
- **波纹删除**：右键菜单 `波纹删除剪辑` 调用 `ripple_delete_clip(clip_id)`，删除片段后把同轨后续片段与其它轨道中起点 ≥ 被删片段结束点的片段整体左移被删时长（下限 0），清除选中与吸附提示并记一步撤销；状态 `波纹删除 <名称> · 后续剪辑前移 x.xxs`。
- **音频波形轨道**：第三行 `+音频` 按钮（id 0x935）每次点击按现有音频剪辑数循环添加 `sentinel_hum`(1.0s, 循环) → `win`(1.5s) → `collect`(0.30s) → `pulse`(0.10s) → `lose`(1.5s) 到 `音频波形 · Audio` 轨（起点为播放头 0.05s 吸附并夹取到时间线内），记一步撤销；`add_audio_clip` 可被 MCP 复用。
- **缩放/平移视图**：`Ctrl+滚轮` 以指针所在时间为锚缩放（跨度夹在 0.25s 与全长时间线之间，最小约总长/64）；滚轮或工具栏 `<` `>` 平移（滚轮每格 15% 视图跨度，按钮 30%）；`适应` 复位到 `0..duration_s`；`-` / `+` 以视图中心缩放 1.35x。视图仅是宿主 UI 状态，不写入 JSON；读取时间线/启动时自动适应全长。刻度尺按视图跨度自动选择主刻度步进（0.02/0.05/0.1/0.2/0.25/0.5/1/2/5/10/20/50/100s）与半步次刻度；片段与关键帧按绝对时间映射到轨道窗口并裁剪绘制；播放时播放头离开视图会自动翻页跟随。
- **关键帧单选/多选/框选**：点击关键帧（右边缘裁剪优先）单选并进入拖动；`Shift+点击` 切换该键的加减选（不拖拽）；在空白轨道按下并拖动绘制框选矩形（松手保留框内关键帧，不移动播放头），`Shift+在轨道任意处按下拖动` 以当前选择为基底追加框选；点击片段主体/刻度尺/轨道头或普通空白单击清除关键帧选择。选中键统一以金色方框+金色十字高亮，第三行徽标显示 `已选 N 关键帧`。
- **整组移动关键帧**：拖动任一已选关键帧时，若它属于多选则整组移动，否则仅单选该键移动。所有选中键共享同一时间差 delta（保持组内相对偏移与各片段内索引顺序）；delta 被夹取使选中键不越过未选中的相邻关键帧（保持 ≥0.02s）、不超出片段 `0..=duration_s`；若某键在边界处被夹住，整组都停在同样的 delta 上。单键拖动同样走该路径。
- **分割剪辑**：选中片段后点 `分割`；播放头必须位于片段内部且两侧各 ≥0.1s。`skeleton` 拆为两个同参数独立片段，右段 `source_in_s = (source_in_s + local) mod source_duration_s` 保证源内容连续；`transform` / `camera` 在分割时刻采样边界值，左段末尾与右段开头各补一个边界关键帧，并把右侧剩余关键帧平移为局部时间，保证分割前后采样连续。右半段命名为 `原名 (2)` 并被选中；任一段不自动延长到相邻片段之外。
- **在播放头处加关键帧**：选中 `transform` / `camera` 片段且播放头位于片段内（±0.0001s）时点 `+关键帧`（骨骼片段提示无可编辑关键帧）。`transform` 取当前 `StudioState` 演员变换（暂停后可在独立视口拖动角色/用 Q/E 旋转），`camera` 取当前 `OrbitCamera`（暂停后在视口右键环绕/中键平移/Ctrl+滚轮缩放）；局部时间 = `playhead - clip.start_s`，若已有 ±0.02s 内关键帧则更新其值，否则插入并保持按时间排序。
- **批量删除关键帧**：点 `-关键帧`、右键菜单 `删除选中关键帧` 或按 `Delete`（有选中关键帧时优先删键，否则沿用删除选中角色）；按片段分组从高索引向低删除，每个 `transform` / `camera` 片段至少保留 1 个关键帧（全选删除时保留索引 0）；一次删除记一步撤销；若一个都删不掉则提示且不记撤销。
- **吸附（Snap）**：第三行控制 `吸附 开/关` 与四个吸附源（默认全开）：`网格` = 当前刻度尺次刻度（`ruler_tick_step(view_span)*0.5`，全长 8s 视图为 0.5s，画成淡色网格线）；`关键帧` = 所有 `transform`/`camera` 关键帧的绝对时间（排除本次拖动中选中的键）；`播放头` = `playhead_s`；`游标` = 游标标记时间。拖动关键帧时只对锚点（被按住的关键帧）计算吸附：8px 换算为秒的捕获半径内选择最近候选，距离相同按 `播放头 > 游标 > 关键帧 > 网格` 优先；吸附后的 delta 再经整组边界夹取。若最终锚点确实落在吸附时间上，绘制绿色吸附竖线 + `吸附 · 源 时间` 胶囊（松手后保留 1.5s 淡出）；若被夹取偏移则只显示普通移动状态。吸附阈值/网格随缩放视图变化，不写入 JSON。
- **游标标记（Cursor Marker）**：通过右键菜单 `在 x.xxs 设置/清除游标标记`（或第三行 `清除游标 x.xxs` 按钮）在任意时间放置一个青色竖线 + `游标 x.xxs` 胶囊；游标是吸附源之一，但不参与播放/采样、不写入 JSON。
- **右键上下文菜单**：在时间尺、轨道头或轨道（`lanes`）内右键打开，不移动播放头。右键未选中的关键帧会单选它，右键已在多选中的关键帧保留多选，右键片段主体选中该片段并保留关键帧选择。菜单项：`删除选中关键帧 (N)`、`全选关键帧 (T)`、`清空关键帧选择 (N)`、分隔线、`分割剪辑`、`在播放头处加关键帧`、`复制剪辑`、`删除剪辑`、分隔线、`在 x.xxs 设置播放头`、`在 x.xxs 设置游标标记`、`清除游标标记`；不可用项置灰且点击无效。左键点击菜单项执行并关闭；点击菜单外/再次右键/滚轮/`Esc` 关闭（点击菜单外只关闭菜单，不触发底层时间线/工具栏动作）。菜单在引擎 overlay HUD 层绘制（`SceneWgpuBackend::set_ui_overlay`），绘制在基础 HUD 字形之后，因此不透明面板不会被底层文字穿透；菜单布局始终夹在时间线面板内。
- **复制/删除剪辑**：工具栏按钮；复制体放在原剪辑后并选中；删除后清除选择。
- **`+ 角色`**：为当前选中角色追加 `skeleton`（若模型有蒙皮 clip 0）与 `transform`（3 个关键帧）轨道，已存在则跳过。
- **撤销/重做**：工具栏「撤销 / 重做」或 `Ctrl+Z` / `Ctrl+Y`，64 步快照；播放/scrub/缩放平移导航、选择/框选/游标标记/菜单开关不记步；单/多关键帧拖动、剪辑移动/裁剪在首次实际移动（>0.5px）时记录一次快照，单击选中不产生空撤销步；单键与整组拖动均只记一步；复制/删除/分割/加关键帧/批量删除关键帧/循环/倍速/`+角色` 按钮或菜单编辑各记一步；撤销/重做/读取时间线会清空关键帧选择并关闭菜单，读取时间线还会清除游标与撤销栈。
- **保存/读取**：工具栏「保存 / 读取」或 `Ctrl+S` / `Ctrl+O`；保存写 `assets/animations/studio_sequence.motion.json`，读取先完整校验再替换，失败保留当前时间线并显示错误。

## 5. 明确不做/边界

- 骨骼动画只采样各模型 clip 0；同轨道多 clip 已支持非线性交叉混合（transform/camera 数值混合，skeleton 用 GPU 最多 4 段姿态混合，取权重最高的最多 4 个片段并归一化；每个蒙皮模型每帧最多上传 8 组四时钟姿态调色板 key，超出时回退到首组）；音频轨支持波形展示与完整剪辑（裁剪/波纹/全轨波纹/滚动/滑移/滑动/分割/删除/波纹删除/源偏移），但不做音频-画面对齐或宿主试听播放（展馆音频馆为静音波形/包络模拟，真实设备输出仅在游戏窗口 `DeviceAudio`）；视频轨支持 GIF/APNG/MJPEG·RGB AVI/Y4M 解码素材的完整时间线剪辑（裁剪/波纹/全轨波纹/滚动/滑移/滑动/分割/源偏移/删除/波纹删除/胶片缩略图），但不含音轨、不做音视频同步或 3D 场景内视频纹理播放；**H.264/HEVC/AV1/VP9、MP4/MKV/WebM 容器、硬件解码与视频导出仍不做**。
- 波纹/滚动/滑移仅作用于同一轨道；滚动要求两片段首尾相接（`<= 0.02s`）；滑移对关键帧片段仅在末键早于片段末尾时有右移余量；不做跨轨波纹（ripple all tracks）、波纹删除（ripple delete）与滑动（slide，移动片段并推挤邻居）。
- 曲线编辑器支持直线/阶梯/缓动/贝塞尔与每频道切线手柄，但不做曲线模板库、自动钳制切线（auto-clamped）、曲线缩放区域编辑与多通道叠加显示。
- 吸附仅作用于关键帧拖动（单键/整组）；片段移动沿用 0.05s 起点网格吸附，片段裁剪/波纹/滚动/滑移不吸附；不提供范围标记/区间循环标记（仅单个游标标记）。
- 时间线撤销栈、缩放/平移视图、吸附开关、游标标记、右键菜单、编辑工具（含 Slide）与关键帧选择均为宿主内存态（不写入 JSON）；关键帧 `interp`/`handles`、剪辑 `fade_curve` 与骨骼/音频/视频 `source_in_s`、音频剪辑与 `audio` 轨、视频剪辑与 `video` 轨属于时间线文档会写入 JSON；重启/读取后保留已保存的时间线与曲线设置，不保留撤销历史、选择、视图位置、吸附开关、编辑工具、当前曲线模板与游标。
- 分割/加关键帧不做自动交叉淡化或自动吸附到相邻关键帧时间（仅 upsert 时 0.02s 内更新已有键）。
