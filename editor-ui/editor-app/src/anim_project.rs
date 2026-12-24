//! 工程动画资产（`trit-animation 1`）→ `trit-anim` 内核剪辑。
//!
//! 动画工作区以前只播 r13 原型动作（editor-core 里的 6 个示例动作）。这里读真实工程资产
//! `assets/animations/studio_sequence.motion.json`（契约见 `50-app/docs/ANIMATION_CONTRACT.md`）：
//!
//! - **角色骨骼 · SentinelSway**：3 段 skeleton 片段（只有 clip 引用，没有关键帧数据）
//! - **主角变换 · Transform**：5 个关键帧（`position_mm` / `yaw_deg` / `scale`）→ 组装成内核
//!   `trit_anim::AnimationClip`：`Translation`（整数毫米 Vec3i）+ `Rotation`（绕 Y 的 Q30 四元数）
//!   + `Scale`（Q16 三轴），时间轴整数纳秒，`AnimationClip::new` 校验，`sample()` 采样。
//! - **镜头环绕 · Camera**：5 个关键帧（`target_mm` / `yaw_deg` / `pitch_deg` / `distance_mm`）→ 内核剪辑：
//!   `Translation`（目标点）+ `Component("camera.yaw_deg" | "camera.pitch_deg" | "camera.distance_mm")` 浮点轨。
//!
//! 动画工作区把 Transform 剪辑映射成一条 r13 通道动作（`editor_clip`）：根位移 X（cm）、
//! 根高度 Y（cm，按骨架默认根高 92cm 重定基）、根位移 Z（cm，相对首键）、身体转向 Yaw、整体挤压。
//! 右栏「工程动画 · trit-anim 内核」卡片的读数直接来自 `clip.sample()`，不是 r13 自己的插值。

use std::path::{Path, PathBuf};

use serde_json::Value;
use trit_anim::{
    AnimationClip, Interpolation, Keyframe, KeyframeValue, LoopMode, Marker, Track, TrackProperty,
    TrackTarget,
};
use trit_scene::EntityId;

use crate::anim::{
    self, humanoid_defs, Clip, Interp, Key, CH_BODY_YAW, CH_ROOT_X, CH_ROOT_Y, CH_ROOT_Z, CH_SQUASH,
};

/// 工程动画资产相对资产根目录的路径。
pub const MOTION_REL: &str = "animations/studio_sequence.motion.json";

/// 动作库里那条工程动作的名字（`intern` 成 `&'static str` 进 r13 Clip）。
pub const EDITOR_CLIP_NAME: &str = "工程 · 主角移动/弹跳";

/// r13 人形骨架的根高度默认值（cm）：工程位置的绝对 Y（世界 mm）重定基到它。
const RIG_ROOT_Y_CM: f64 = 92.0;
const Q30_ONE: f64 = 1_073_741_824.0;
const Q16_ONE: f64 = 65_536.0;

/// 镜头轨在内核剪辑里的三条组件轨名（`trit-scene` 组件名规则：小写 / 数字 / `_` / `.` / `-`）。
pub const CAM_YAW: &str = "camera.yaw_deg";
pub const CAM_PITCH: &str = "camera.pitch_deg";
pub const CAM_DIST: &str = "camera.distance_mm";

/// 默认资产根目录：`TRIT_STUDIO_ASSETS` 优先，否则 `50-app/assets`（相对源码树）。
pub fn default_assets_root() -> PathBuf {
    if let Some(p) = std::env::var_os("TRIT_STUDIO_ASSETS") {
        return PathBuf::from(p);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

// ── JSON 小工具 ──────────────────────────────────────────────

fn get_f64(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64)
}

fn get_i64(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(Value::as_i64)
}

fn get_vec3(v: Option<&Value>) -> Option<[f64; 3]> {
    let a = v?.as_array()?;
    if a.len() != 3 {
        return None;
    }
    Some([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?])
}

/// 契约的 `interp` → 内核插值：`stepped` 阶梯、`ease` 平滑步进，其余（`linear` 默认 / `bezier` /
/// `auto_clamped`）按线性段（内核 `AnimationClip` 没有贝塞尔手柄，曲线编辑仍在 r13 时间轴里做）。
fn interp_of(key: &Value) -> Interpolation {
    match key.get("interp").and_then(Value::as_str).unwrap_or("linear") {
        "stepped" => Interpolation::Step,
        "ease" => Interpolation::SmoothStep,
        _ => Interpolation::Linear,
    }
}

fn sec_to_ns(s: f64) -> u64 {
    (s.max(0.0) * 1e9).round() as u64
}

/// 偏航角（度，绕 Y 轴）→ 内核四元数 `[x, y, z, w]` Q30。
fn yaw_to_q30(yaw_deg: f64) -> [i32; 4] {
    let half = yaw_deg.to_radians() * 0.5;
    [
        0,
        (half.sin() * Q30_ONE).round() as i32,
        0,
        (half.cos() * Q30_ONE).round() as i32,
    ]
}

/// 内核四元数 Q30 `[x, y, z, w]` → 绕 Y 的偏航角（度）。纯偏航轨 `x = z = 0`，还原是精确的。
fn q30_to_yaw_deg(q: [i32; 4]) -> f64 {
    2.0 * (q[1] as f64).atan2(q[3] as f64).to_degrees()
}

// ── 数据结构 ──────────────────────────────────────────────────

/// 变换轨的一个关键帧（JSON 原值镜像；字段保留给单测与后续曲线编辑用）。
#[derive(Clone, Debug, PartialEq)]
pub struct TransformKey {
    pub time_s: f64,
    pub pos_mm: [f64; 3],
    pub yaw_deg: f64,
    pub scale: f64,
    /// 契约里的 `interp`（`linear` 默认 / `stepped` / `ease` / …），原样保留。
    pub interp: String,
}

/// 主角变换轨：JSON 关键帧 + 对应的内核 `trit-anim` 剪辑。
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct TransformClipData {
    pub id: i64,
    pub name: String,
    pub start_s: f64,
    pub duration_s: f64,
    /// 内核轨的目标实体（取 JSON 的 `actor_id`，缺省 1）。
    pub entity: EntityId,
    /// r13 通道「重定基」用的锚点 = 资产首键的 (Y, Z)（世界 mm）。
    /// 编辑首键高度后锚点不变，否则「根高 92cm ↔ 世界 mm」的换算会漂。
    pub anchor_yz: (f64, f64),
    pub keys: Vec<TransformKey>,
    pub clip: AnimationClip,
}

/// 镜头轨：JSON 关键帧 + 对应的内核 `trit-anim` 剪辑。
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct CameraClipData {
    pub id: i64,
    pub name: String,
    pub start_s: f64,
    pub duration_s: f64,
    pub entity: EntityId,
    pub keys: Vec<CameraKey>,
    pub clip: AnimationClip,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct CameraKey {
    pub time_s: f64,
    pub target_mm: [f64; 3],
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    pub distance_mm: f64,
}

/// 骨骼轨的一段片段（只有 clip 名与源时长；权重混合由游戏侧 GPU 蒙皮做）。
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct SkeletonClipData {
    pub id: i64,
    pub name: String,
    pub start_s: f64,
    pub duration_s: f64,
    pub clip_name: String,
    pub source_duration_s: f64,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct TrackData {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub skeleton: Vec<SkeletonClipData>,
    pub transform: Option<TransformClipData>,
    pub camera: Option<CameraClipData>,
}

/// 内核 `sample()` 的变换读数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformSample {
    pub pos_mm: [i64; 3],
    pub yaw_deg: f64,
    pub scale: f64,
}

/// 内核 `sample()` 的镜头读数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraSample {
    pub target_mm: [i64; 3],
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    pub distance_mm: f64,
}

/// 整份工程动画资产。
#[derive(Clone, Debug)]
pub struct AnimProject {
    pub path: PathBuf,
    pub bytes: u64,
    /// 原始 JSON（保留所有其它轨 / 剪辑 / sequence 字段；写回时只替换 transform 剪辑的 keys）。
    pub root: Value,
    /// 文件里的 schema 标识（校验用，不在界面上显示）。
    #[allow(dead_code)]
    pub schema: String,
    pub fps: f64,
    pub duration_s: f64,
    pub tracks: Vec<TrackData>,
    /// 解析 / 组装内核剪辑时遇到的问题（有值时对应轨缺席，但其余照常可用）。
    pub errors: Vec<String>,
}

impl AnimProject {
    /// 从默认资产根读 `animations/studio_sequence.motion.json`。
    pub fn load_default() -> Result<Self, String> {
        Self::load_from(&default_assets_root())
    }

    /// 从资产根读工程动画资产。
    pub fn load_from(assets_root: &Path) -> Result<Self, String> {
        let path = assets_root.join(MOTION_REL);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("读不到工程动画资产 {}：{e}", path.display()))?;
        let bytes = text.len() as u64;
        Self::parse(&text, path, bytes)
    }

    /// 解析 `trit-animation 1` JSON 并组装内核剪辑。
    pub fn parse(text: &str, path: PathBuf, bytes: u64) -> Result<Self, String> {
        let root: Value =
            serde_json::from_str(text).map_err(|e| format!("动画资产 JSON 解析失败：{e}"))?;
        let schema = root
            .get("schema")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut errors = Vec::new();
        if schema != "trit-animation 1" {
            errors.push(format!("动画文件格式不支持：{schema}"));
        }
        let seq = root.get("sequence").cloned().unwrap_or(Value::Null);
        let fps = get_f64(&seq, "fps").unwrap_or(30.0);
        let duration_s = get_f64(&seq, "duration_s").unwrap_or(0.0);
        let mut tracks = Vec::new();
        if let Some(arr) = seq.get("tracks").and_then(Value::as_array) {
            for tv in arr {
                let id = get_i64(tv, "id").unwrap_or(0);
                let name = tv
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("(未命名轨道)")
                    .to_string();
                let kind = tv
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let actor = tv.get("actor_id").and_then(Value::as_i64).unwrap_or(1).max(1) as u64;
                let entity = EntityId::new(actor).unwrap_or(EntityId::from_u64(1).unwrap());
                let mut td = TrackData {
                    id,
                    name,
                    kind,
                    ..Default::default()
                };
                for cv in tv.get("clips").and_then(Value::as_array).into_iter().flatten() {
                    let cid = get_i64(cv, "id").unwrap_or(0);
                    let cname = cv
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("(剪辑)")
                        .to_string();
                    let start_s = get_f64(cv, "start_s").unwrap_or(0.0);
                    let c_dur = get_f64(cv, "duration_s").unwrap_or(0.0);
                    let kv = cv.get("kind").cloned().unwrap_or(Value::Null);
                    let ty = kv.get("type").and_then(Value::as_str).unwrap_or("");
                    match ty {
                        "skeleton" => td.skeleton.push(SkeletonClipData {
                            id: cid,
                            name: cname,
                            start_s,
                            duration_s: c_dur,
                            clip_name: kv
                                .get("clip_name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            source_duration_s: get_f64(&kv, "source_duration_s")
                                .unwrap_or(c_dur),
                        }),
                        "transform" => match build_transform(cid, &cname, start_s, c_dur, entity, &kv, None)
                        {
                            Ok(t) => td.transform = Some(t),
                            Err(e) => errors.push(format!("transform 剪辑「{cname}」：{e}")),
                        },
                        "camera" => match build_camera(cid, &cname, start_s, c_dur, entity, &kv) {
                            Ok(c) => td.camera = Some(c),
                            Err(e) => errors.push(format!("camera 剪辑「{cname}」：{e}")),
                        },
                        other => errors.push(format!("剪辑「{cname}」类型 {other:?} 暂不支持")),
                    }
                }
                tracks.push(td);
            }
        }
        Ok(Self {
            path,
            bytes,
            root,
            schema,
            fps,
            duration_s,
            tracks,
            errors,
        })
    }

    /// 主角变换轨（可能有且只有一条）。
    pub fn transform(&self) -> Option<&TransformClipData> {
        self.tracks.iter().find_map(|t| t.transform.as_ref())
    }

    /// 镜头轨。
    pub fn camera(&self) -> Option<&CameraClipData> {
        self.tracks.iter().find_map(|t| t.camera.as_ref())
    }

    /// 骨骼轨的全部片段数。
    pub fn skeleton_clip_count(&self) -> usize {
        self.tracks.iter().map(|t| t.skeleton.len()).sum()
    }

    /// 内核剪辑总览：`(剪辑数, 轨数, 关键帧数)`。
    pub fn kernel_totals(&self) -> (usize, usize, usize) {
        let mut clips = 0;
        let mut tr = 0;
        let mut kf = 0;
        for t in &self.tracks {
            if let Some(c) = &t.transform {
                clips += 1;
                tr += c.track_count();
                kf += c.keyframe_count();
            }
            if let Some(c) = &t.camera {
                clips += 1;
                tr += c.track_count();
                kf += c.keyframe_count();
            }
        }
        (clips, tr, kf)
    }

    /// 把动画工作区里对「工程 · 主角移动/弹跳」（r13 通道动作）的编辑写回资产：
    ///
    /// - 取 5 条身体通道（根位移 X/Y/Z、身体转向、整体挤压）全部关键帧的输出帧并集做候选帧；
    /// - 每帧用 r13 `Clip::sample` 取通道值，按 [`TransformClipData::editor_clip`] 的映射**逆变换**回
    ///   契约的 `position_mm`（Y/Z 以资产锚点 `anchor_yz` 重定基，X 直接 cm×10）、`yaw_deg`、`scale`；
    ///   缓动没改的键保留原 `interp` 字符串，改了的写 `stepped / linear / ease`；
    /// - 与现有 `keys` 逐键比对（带量化容差），没变 → `Ok(false)` 什么都不做；
    /// - 变了 → 只替换 `root.sequence.tracks[*].clips[*].kind.keys`（其余轨 / 字段原样保留），
    ///   `trit_anim::AnimationClip::new` 重新校验重建内核剪辑，写盘 `path`，`Ok(true)`。
    pub fn sync_from_editor_clip(&mut self, clip: &Clip) -> Result<bool, String> {
        let Some(tc) = self.transform().cloned() else {
            return Ok(false);
        };
        if clip.channels.len() <= CH_SQUASH {
            return Ok(false);
        }
        let fps = anim::FPS as f64;
        let start_s = tc.start_s;
        let dur = tc.duration_s;
        let f_lo = start_s * fps;
        let f_hi = (start_s + dur) * fps;
        // 1) 候选帧：身体 5 通道所有键（含被 Warp 推到输出时间轴上的位置）
        let body = [CH_ROOT_X, CH_ROOT_Y, CH_ROOT_Z, CH_BODY_YAW, CH_SQUASH];
        let mut frames: Vec<f64> = Vec::new();
        for &ch in &body {
            for ki in 0..clip.channels[ch].keys.len() {
                let f = clip.key_out_frame(ch, ki) as f64;
                if f >= f_lo - 0.05 && f <= f_hi + 0.05 {
                    frames.push((f.clamp(f_lo, f_hi) * 1000.0).round() / 1000.0);
                }
            }
        }
        frames.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        frames.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
        if frames.is_empty() {
            return Ok(false);
        }
        // 2) 逆映射回契约关键帧
        let (ay, az) = tc.anchor_yz;
        let old_keys = tc.keys.clone();
        let mut new_keys: Vec<TransformKey> = Vec::with_capacity(frames.len());
        for &f in &frames {
            let ff = f as f32;
            let t_s = (((f / fps - start_s).clamp(0.0, dur)) * 1e4).round() / 1e4;
            let x_cm = clip.sample(CH_ROOT_X, ff) as f64;
            let y_cm = clip.sample(CH_ROOT_Y, ff) as f64;
            let z_cm = clip.sample(CH_ROOT_Z, ff) as f64;
            let yaw = clip.sample(CH_BODY_YAW, ff) as f64;
            let sq = clip.sample(CH_SQUASH, ff) as f64;
            let pos_mm = [
                round_to(x_cm * 10.0, 0.01),
                round_to(ay + (y_cm - RIG_ROOT_Y_CM) * 10.0, 0.01),
                round_to(az + z_cm * 10.0, 0.01),
            ];
            // 该帧的缓动：优先取根 X 通道上那一帧的键，没有就找任意身体通道
            let mut r13_it: Option<Interp> = None;
            for &ch in &body {
                if let Some(k) = clip.channels[ch]
                    .keys
                    .iter()
                    .find(|k| (k.frame as f64 - f).abs() < 2e-3)
                {
                    r13_it = Some(k.interp);
                    break;
                }
            }
            let interp = match r13_it {
                Some(it) => {
                    let old = old_keys.iter().find(|k| (k.time_s - t_s).abs() < 2e-3);
                    match old {
                        Some(o) if r13_interp_of(&o.interp) == it => o.interp.clone(),
                        _ => interp_to_json(it).to_string(),
                    }
                }
                None => "linear".to_string(),
            };
            new_keys.push(TransformKey {
                time_s: t_s,
                pos_mm,
                yaw_deg: round_to(yaw, 0.001),
                scale: round_to(sq, 0.001),
                interp,
            });
        }
        // 3) 没变 → 不写盘
        if new_keys.len() == old_keys.len()
            && new_keys.iter().zip(&old_keys).all(|(a, b)| key_close(a, b))
        {
            return Ok(false);
        }
        // 4) 只换 transform 剪辑的 keys，其它字段原样保留
        let keys_json = keys_to_json(&new_keys);
        let mut patched = false;
        if let Some(tracks) = self
            .root
            .get_mut("sequence")
            .and_then(|s| s.get_mut("tracks"))
            .and_then(Value::as_array_mut)
        {
            'outer: for tv in tracks.iter_mut() {
                if let Some(clips) = tv.get_mut("clips").and_then(Value::as_array_mut) {
                    for cv in clips.iter_mut() {
                        let is_tr = cv
                            .get("kind")
                            .and_then(|k| k.get("type"))
                            .and_then(Value::as_str)
                            == Some("transform");
                        if is_tr {
                            if let Some(kv) =
                                cv.get_mut("kind").and_then(|k| k.get_mut("keys"))
                            {
                                *kv = keys_json.clone();
                                patched = true;
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
        if !patched {
            return Err("资产 JSON 里找不到 transform 剪辑的 keys".into());
        }
        // 5) 内核剪辑重建 + 校验（AnimationClip::new 会检查时间轴/轨道合法性）
        let kv = serde_json::json!({ "keys": keys_json });
        let new_tc = build_transform(
            tc.id,
            &tc.name,
            tc.start_s,
            tc.duration_s,
            tc.entity,
            &kv,
            Some(tc.anchor_yz),
        )?;
        // 6) 写盘（格式化 2 空格 + 文件末尾换行）
        let mut text = serde_json::to_string_pretty(&self.root)
            .map_err(|e| format!("序列化动画资产失败：{e}"))?;
        text.push('\n');
        std::fs::write(&self.path, &text)
            .map_err(|e| format!("写 {} 失败：{e}", self.path.display()))?;
        self.bytes = text.len() as u64;
        // 7) 内存里同步换上新剪辑
        for t in self.tracks.iter_mut() {
            if t.transform.is_some() {
                t.transform = Some(new_tc);
                break;
            }
        }
        Ok(true)
    }

    /// 把整份 `root` 格式化写回 `path`（2 空格 + 文件末尾换行），更新 `bytes`。
    fn commit_root(&mut self) -> Result<(), String> {
        let mut text = serde_json::to_string_pretty(&self.root)
            .map_err(|e| format!("序列化动画资产失败：{e}"))?;
        text.push('\n');
        std::fs::write(&self.path, &text)
            .map_err(|e| format!("写 {} 失败：{e}", self.path.display()))?;
        self.bytes = text.len() as u64;
        Ok(())
    }

    /// 写回镜头轨：起止 / 时长 + 整组镜头关键帧（`CameraKey`）。
    /// 校验时间轴与数值合法 → `build_camera` 重建内核剪辑（`AnimationClip::new` 校验）→ 写盘。
    /// 与现有值逐项比对，没改返回 `Ok(false)` 不碰磁盘。
    pub fn update_camera_clip(
        &mut self,
        clip_id: i64,
        start_s: f64,
        duration_s: f64,
        keys: &[CameraKey],
    ) -> Result<bool, String> {
        let old = self
            .camera()
            .cloned()
            .ok_or_else(|| "资产里没有镜头剪辑".to_string())?;
        if old.id != clip_id {
            return Err("镜头剪辑 id 对不上".to_string());
        }
        if !(start_s.is_finite() && duration_s.is_finite() && start_s >= 0.0 && duration_s > 0.0)
        {
            return Err("镜头剪辑起止时间不合法".into());
        }
        if start_s + duration_s > self.duration_s + 1e-6 {
            return Err(format!(
                "镜头剪辑 {:.2}–{:.2}s 超出序列时长 {:.2}s",
                start_s,
                start_s + duration_s,
                self.duration_s
            ));
        }
        if keys.is_empty() {
            return Err("镜头轨至少保留 1 个关键帧".into());
        }
        let mut cleaned: Vec<CameraKey> = Vec::with_capacity(keys.len());
        for k in keys {
            let vals = [
                k.time_s,
                k.target_mm[0],
                k.target_mm[1],
                k.target_mm[2],
                k.yaw_deg,
                k.pitch_deg,
                k.distance_mm,
            ];
            if vals.iter().any(|v| !v.is_finite()) {
                return Err("镜头关键帧有非有限数值".into());
            }
            if k.time_s < 0.0 || k.time_s > duration_s + 1e-6 {
                return Err(format!(
                    "镜头关键帧 time_s = {:.2} 超出 [0, {duration_s:.2}]",
                    k.time_s
                ));
            }
            let mut key = k.clone();
            key.time_s = round_to(k.time_s.clamp(0.0, duration_s), 1e-4);
            key.target_mm = [
                round_to(k.target_mm[0], 0.01),
                round_to(k.target_mm[1], 0.01),
                round_to(k.target_mm[2], 0.01),
            ];
            key.yaw_deg = round_to(k.yaw_deg, 0.001);
            key.pitch_deg = round_to(k.pitch_deg, 0.001);
            key.distance_mm = round_to(k.distance_mm, 0.01);
            cleaned.push(key);
        }
        cleaned.sort_by(|a, b| a.time_s.partial_cmp(&b.time_s).unwrap_or(std::cmp::Ordering::Equal));
        for w in cleaned.windows(2) {
            if (w[1].time_s - w[0].time_s).abs() < 5e-4 {
                return Err(format!(
                    "镜头关键帧时间重复：{:.2}s（两个键不能在同一时刻）",
                    w[1].time_s
                ));
            }
        }
        let same = (old.start_s - start_s).abs() < 1e-6
            && (old.duration_s - duration_s).abs() < 1e-6
            && cleaned.len() == old.keys.len()
            && cleaned.iter().zip(&old.keys).all(|(a, b)| camera_key_close(a, b));
        if same {
            return Ok(false);
        }
        let keys_json = camera_keys_to_json(&cleaned);
        let mut patched = false;
        if let Some(tracks) = self
            .root
            .get_mut("sequence")
            .and_then(|s| s.get_mut("tracks"))
            .and_then(Value::as_array_mut)
        {
            'outer: for tv in tracks.iter_mut() {
                if let Some(clips) = tv.get_mut("clips").and_then(Value::as_array_mut) {
                    for cv in clips.iter_mut() {
                        let is_cam = cv
                            .get("kind")
                            .and_then(|k| k.get("type"))
                            .and_then(Value::as_str)
                            == Some("camera");
                        let id_ok = cv.get("id").and_then(Value::as_i64) == Some(clip_id);
                        if is_cam && id_ok {
                            if let Some(obj) = cv.as_object_mut() {
                                obj.insert("start_s".into(), num(start_s));
                                obj.insert("duration_s".into(), num(duration_s));
                            }
                            if let Some(kv) =
                                cv.get_mut("kind").and_then(|k| k.get_mut("keys"))
                            {
                                *kv = keys_json.clone();
                                patched = true;
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
        if !patched {
            return Err("资产 JSON 里找不到镜头剪辑".into());
        }
        let kv = serde_json::json!({ "keys": keys_json });
        let new_cam =
            build_camera(clip_id, &old.name, start_s, duration_s, old.entity, &kv)?;
        self.commit_root()?;
        for t in self.tracks.iter_mut() {
            if let Some(c) = &mut t.camera {
                if c.id == clip_id {
                    *c = new_cam;
                    break;
                }
            }
        }
        Ok(true)
    }

    /// 写回骨骼轨片段：起止 / 时长 / 源动作名 / 源时长（骨骼片段没有关键帧，权重混合由游戏侧做）。
    /// 校验合法 → 只改对应 clip 的字段 → 写盘；没改返回 `Ok(false)`。
    #[allow(clippy::too_many_arguments)]
    pub fn update_skeleton_clip(
        &mut self,
        clip_id: i64,
        start_s: f64,
        duration_s: f64,
        clip_name: &str,
        source_duration_s: f64,
    ) -> Result<bool, String> {
        let old = self
            .tracks
            .iter()
            .flat_map(|t| t.skeleton.iter())
            .find(|s| s.id == clip_id)
            .cloned()
            .ok_or_else(|| "找不到骨骼片段".to_string())?;
        if !(start_s.is_finite() && duration_s.is_finite() && source_duration_s.is_finite()) {
            return Err("骨骼片段有非有限数值".into());
        }
        let name = clip_name.trim();
        if name.is_empty() {
            return Err("骨骼动作名不能为空".into());
        }
        if start_s < 0.0 || duration_s <= 0.0 || source_duration_s <= 0.0 {
            return Err("骨骼片段起止 / 时长必须为正".into());
        }
        if start_s + duration_s > self.duration_s + 1e-6 {
            return Err(format!(
                "骨骼片段 {:.2}–{:.2}s 超出序列时长 {:.2}s",
                start_s,
                start_s + duration_s,
                self.duration_s
            ));
        }
        let same = (old.start_s - start_s).abs() < 1e-6
            && (old.duration_s - duration_s).abs() < 1e-6
            && (old.source_duration_s - source_duration_s).abs() < 1e-6
            && old.clip_name == name;
        if same {
            return Ok(false);
        }
        let mut patched = false;
        if let Some(tracks) = self
            .root
            .get_mut("sequence")
            .and_then(|s| s.get_mut("tracks"))
            .and_then(Value::as_array_mut)
        {
            'outer: for tv in tracks.iter_mut() {
                if let Some(clips) = tv.get_mut("clips").and_then(Value::as_array_mut) {
                    for cv in clips.iter_mut() {
                        let is_skel = cv
                            .get("kind")
                            .and_then(|k| k.get("type"))
                            .and_then(Value::as_str)
                            == Some("skeleton");
                        let id_ok = cv.get("id").and_then(Value::as_i64) == Some(clip_id);
                        if is_skel && id_ok {
                            if let Some(obj) = cv.as_object_mut() {
                                obj.insert("start_s".into(), num(start_s));
                                obj.insert("duration_s".into(), num(duration_s));
                            }
                            if let Some(kv) = cv.get_mut("kind") {
                                if let Some(obj) = kv.as_object_mut() {
                                    obj.insert("clip_name".into(), Value::String(name.to_owned()));
                                    obj.insert(
                                        "source_duration_s".into(),
                                        num(source_duration_s),
                                    );
                                    patched = true;
                                    break 'outer;
                                }
                            }
                        }
                    }
                }
            }
        }
        if !patched {
            return Err("资产 JSON 里找不到骨骼片段".into());
        }
        self.commit_root()?;
        for t in self.tracks.iter_mut() {
            for s in t.skeleton.iter_mut() {
                if s.id == clip_id {
                    s.start_s = start_s;
                    s.duration_s = duration_s;
                    s.clip_name = name.to_owned();
                    s.source_duration_s = source_duration_s;
                }
            }
        }
        Ok(true)
    }
}

// ── 内核剪辑构造 ──────────────────────────────────────────────

/// 契约 `interp` 字符串 → r13 缓动（写回时用来判断「缓动改没改」）。
fn r13_interp_of(s: &str) -> Interp {
    match s {
        "stepped" => Interp::Step,
        "ease" => Interp::Smooth,
        _ => Interp::Linear,
    }
}

fn interp_to_json(it: Interp) -> &'static str {
    match it {
        Interp::Step => "stepped",
        Interp::Linear => "linear",
        Interp::Smooth => "ease",
    }
}

fn round_to(v: f64, step: f64) -> f64 {
    (v / step).round() * step
}

fn num(v: f64) -> Value {
    serde_json::Number::from_f64(v)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// `TransformKey` 列表 → 契约 JSON 数组（`interp` 为 linear 时省略，跟原文件一致）。
fn keys_to_json(keys: &[TransformKey]) -> Value {
    Value::Array(
        keys.iter()
            .map(|k| {
                let mut m = serde_json::Map::new();
                m.insert("time_s".into(), num(k.time_s));
                m.insert(
                    "position_mm".into(),
                    Value::Array(vec![num(k.pos_mm[0]), num(k.pos_mm[1]), num(k.pos_mm[2])]),
                );
                m.insert("yaw_deg".into(), num(k.yaw_deg));
                m.insert("scale".into(), num(k.scale));
                if k.interp != "linear" {
                    m.insert("interp".into(), Value::String(k.interp.clone()));
                }
                Value::Object(m)
            })
            .collect(),
    )
}

fn key_close(a: &TransformKey, b: &TransformKey) -> bool {
    (a.time_s - b.time_s).abs() < 5e-4
        && (0..3).all(|i| (a.pos_mm[i] - b.pos_mm[i]).abs() < 0.02)
        && (a.yaw_deg - b.yaw_deg).abs() < 2e-3
        && (a.scale - b.scale).abs() < 2e-3
        && r13_interp_of(&a.interp) == r13_interp_of(&b.interp)
}

/// `CameraKey` 列表 → 契约 JSON 数组（与原始镜头键同构：`{time_s, camera:{...}}`）。
fn camera_keys_to_json(keys: &[CameraKey]) -> Value {
    Value::Array(
        keys.iter()
            .map(|k| {
                let mut cam = serde_json::Map::new();
                cam.insert(
                    "target_mm".into(),
                    Value::Array(vec![
                        num(k.target_mm[0]),
                        num(k.target_mm[1]),
                        num(k.target_mm[2]),
                    ]),
                );
                cam.insert("yaw_deg".into(), num(k.yaw_deg));
                cam.insert("pitch_deg".into(), num(k.pitch_deg));
                cam.insert("distance_mm".into(), num(k.distance_mm));
                let mut m = serde_json::Map::new();
                m.insert("time_s".into(), num(k.time_s));
                m.insert("camera".into(), Value::Object(cam));
                Value::Object(m)
            })
            .collect(),
    )
}

fn camera_key_close(a: &CameraKey, b: &CameraKey) -> bool {
    (a.time_s - b.time_s).abs() < 5e-4
        && (0..3).all(|i| (a.target_mm[i] - b.target_mm[i]).abs() < 0.02)
        && (a.yaw_deg - b.yaw_deg).abs() < 2e-3
        && (a.pitch_deg - b.pitch_deg).abs() < 2e-3
        && (a.distance_mm - b.distance_mm).abs() < 0.02
}

fn build_transform(
    id: i64,
    name: &str,
    start_s: f64,
    duration_s: f64,
    entity: EntityId,
    kv: &Value,
    anchor_override: Option<(f64, f64)>,
) -> Result<TransformClipData, String> {
    let raw = kv
        .get("keys")
        .and_then(Value::as_array)
        .ok_or("缺少 keys 数组")?;
    let mut keys = Vec::new();
    let mut tr = Vec::new();
    let mut ro = Vec::new();
    let mut sc = Vec::new();
    for k in raw {
        let time_s = get_f64(k, "time_s").ok_or("关键帧缺少 time_s")?;
        let pos_mm = get_vec3(k.get("position_mm")).ok_or("关键帧缺少 position_mm[3]")?;
        let yaw_deg = get_f64(k, "yaw_deg").unwrap_or(0.0);
        let scale = get_f64(k, "scale").unwrap_or(1.0);
        if !(time_s.is_finite() && yaw_deg.is_finite() && scale.is_finite()) {
            return Err("关键帧有非有限数值".into());
        }
        if time_s < 0.0 || time_s > duration_s + 1e-6 {
            return Err(format!("关键帧 time_s = {time_s} 超出 [0, {duration_s}]"));
        }
        let ns = sec_to_ns(time_s);
        let interp = interp_of(k);
        tr.push(Keyframe::new(
            ns,
            KeyframeValue::Vec3i([
                pos_mm[0].round() as i64,
                pos_mm[1].round() as i64,
                pos_mm[2].round() as i64,
            ]),
            interp,
        ));
        ro.push(Keyframe::new(ns, KeyframeValue::QuatQ30(yaw_to_q30(yaw_deg)), interp));
        let q = |v: f64| -> i32 { ((v * Q16_ONE).round() as i64).clamp(1, i32::MAX as i64) as i32 };
        sc.push(Keyframe::new(ns, KeyframeValue::ScaleQ16([q(scale), q(scale), q(scale)]), interp));
        keys.push(TransformKey {
            time_s,
            pos_mm,
            yaw_deg,
            scale,
            interp: k
                .get("interp")
                .and_then(Value::as_str)
                .unwrap_or("linear")
                .to_string(),
        });
    }
    let anchor_yz = anchor_override.unwrap_or_else(|| {
        keys.first()
            .map(|k| (k.pos_mm[1], k.pos_mm[2]))
            .unwrap_or((0.0, 0.0))
    });
    let tracks = vec![
        Track::new(TrackTarget::new(entity, TrackProperty::Translation), tr),
        Track::new(TrackTarget::new(entity, TrackProperty::Rotation), ro),
        Track::new(TrackTarget::new(entity, TrackProperty::Scale), sc),
    ];
    // 起止打两个标记：起势 / 落回（时间取首末关键帧）。
    let mut markers = Vec::new();
    if let (Some(a), Some(b)) = (keys.first(), keys.last()) {
        markers.push(Marker::new(sec_to_ns(a.time_s), "start"));
        if b.time_s > a.time_s + 1e-6 {
            markers.push(Marker::new(sec_to_ns(b.time_s), "end"));
        }
    }
    let clip = AnimationClip::new(name.to_string(), sec_to_ns(duration_s).max(1), tracks, markers)
        .map_err(|e| format!("动画片段校验失败：{e}"))?;
    Ok(TransformClipData {
        id,
        name: name.to_string(),
        start_s,
        duration_s,
        entity,
        anchor_yz,
        keys,
        clip,
    })
}

fn build_camera(
    id: i64,
    name: &str,
    start_s: f64,
    duration_s: f64,
    entity: EntityId,
    kv: &Value,
) -> Result<CameraClipData, String> {
    let raw = kv
        .get("keys")
        .and_then(Value::as_array)
        .ok_or("缺少 keys 数组")?;
    let mut keys = Vec::new();
    let mut tr = Vec::new();
    let mut yaw = Vec::new();
    let mut pitch = Vec::new();
    let mut dist = Vec::new();
    for k in raw {
        let time_s = get_f64(k, "time_s").ok_or("关键帧缺少 time_s")?;
        let cam = k.get("camera").ok_or("关键帧缺少 camera 对象")?;
        let target_mm = get_vec3(cam.get("target_mm")).ok_or("camera 缺少 target_mm[3]")?;
        let yaw_deg = get_f64(cam, "yaw_deg").unwrap_or(0.0);
        let pitch_deg = get_f64(cam, "pitch_deg").unwrap_or(0.0);
        let distance_mm = get_f64(cam, "distance_mm").unwrap_or(0.0);
        if time_s < 0.0 || time_s > duration_s + 1e-6 {
            return Err(format!("关键帧 time_s = {time_s} 超出 [0, {duration_s}]"));
        }
        let ns = sec_to_ns(time_s);
        let interp = interp_of(k);
        tr.push(Keyframe::new(
            ns,
            KeyframeValue::Vec3i([
                target_mm[0].round() as i64,
                target_mm[1].round() as i64,
                target_mm[2].round() as i64,
            ]),
            interp,
        ));
        yaw.push(Keyframe::new(ns, KeyframeValue::Float(yaw_deg), interp));
        pitch.push(Keyframe::new(ns, KeyframeValue::Float(pitch_deg), interp));
        dist.push(Keyframe::new(ns, KeyframeValue::Float(distance_mm), interp));
        keys.push(CameraKey {
            time_s,
            target_mm,
            yaw_deg,
            pitch_deg,
            distance_mm,
        });
    }
    let tracks = vec![
        Track::new(TrackTarget::new(entity, TrackProperty::Translation), tr),
        Track::new(
            TrackTarget::new(entity, TrackProperty::Component(CAM_YAW.to_string())),
            yaw,
        ),
        Track::new(
            TrackTarget::new(entity, TrackProperty::Component(CAM_PITCH.to_string())),
            pitch,
        ),
        Track::new(
            TrackTarget::new(entity, TrackProperty::Component(CAM_DIST.to_string())),
            dist,
        ),
    ];
    let clip = AnimationClip::new(name.to_string(), sec_to_ns(duration_s).max(1), tracks, Vec::new())
        .map_err(|e| format!("动画片段校验失败：{e}"))?;
    Ok(CameraClipData {
        id,
        name: name.to_string(),
        start_s,
        duration_s,
        entity,
        keys,
        clip,
    })
}

impl TransformClipData {
    /// 内核剪辑轨数（Translation / Rotation / Scale）。
    pub fn track_count(&self) -> usize {
        self.clip.tracks().len()
    }

    /// 内核剪辑关键帧总数。
    pub fn keyframe_count(&self) -> usize {
        self.clip.tracks().iter().map(|t| t.keyframes.len()).sum()
    }

    /// 内核剪辑时长（纳秒）。
    pub fn duration_ns(&self) -> u64 {
        self.clip.duration_ns()
    }

    /// 内核校验结论（`AnimationClip::new` 已校验过一次，这里复核）。
    pub fn validated(&self) -> bool {
        self.clip.validate().is_ok()
    }

    /// 用内核 `AnimationClip::sample` 在序列时间 `seq_t_s` 采样（`Once`：首帧前夹首帧、末帧后夹末帧）。
    pub fn sample(&self, seq_t_s: f64) -> Option<TransformSample> {
        let local = (seq_t_s - self.start_s).clamp(0.0, self.duration_s);
        let pose = self.clip.sample(sec_to_ns(local), LoopMode::Once).ok()?;
        let pos_mm = pose.get(self.entity, &TrackProperty::Translation)?.as_vec3i()?;
        let q = pose.get(self.entity, &TrackProperty::Rotation)?.as_quat_q30()?;
        let sc = pose.get(self.entity, &TrackProperty::Scale)?.as_scale_q16()?;
        Some(TransformSample {
            pos_mm,
            yaw_deg: q30_to_yaw_deg(q),
            scale: sc[0] as f64 / Q16_ONE,
        })
    }

    /// 把内核剪辑的 3 条轨映射成 r13 动画工作区的通道动作（人形 25 通道）：
    /// `CH_ROOT_X` / `CH_ROOT_Y` / `CH_ROOT_Z`（cm）、`CH_BODY_YAW`（°）、`CH_SQUASH`（×）。
    /// 关键帧时间 =（`start_s` + 键的秒）→ 30 fps 帧；根高度按骨架默认 92cm 重定基、纵深相对首键。
    pub fn editor_clip(&self) -> Clip {
        let fps = anim::FPS as f64;
        let base_len = (((self.start_s + self.duration_s) * fps).round() as f32).max(1.0);
        let mut clip = anim::clip_from_defs(
            humanoid_defs(),
            anim::intern(EDITOR_CLIP_NAME),
            false,
            base_len,
            &[],
            &[],
        );
        let tr = self.clip.track(self.entity, &TrackProperty::Translation);
        let ro = self.clip.track(self.entity, &TrackProperty::Rotation);
        let sc = self.clip.track(self.entity, &TrackProperty::Scale);
        let (Some(tr), Some(ro), Some(sc)) = (tr, ro, sc) else {
            return clip;
        };
        let n = tr.keyframes.len().min(ro.keyframes.len()).min(sc.keyframes.len());
        let (first_y, first_z) = self.anchor_yz;
        let mut rows: Vec<(f32, f32, f32, f32, f32, f32)> = Vec::new(); // frame, x, y, z, yaw, scale
        for i in 0..n {
            let t_ns = tr.keyframes[i].time_ns;
            let frame = ((self.start_s + t_ns as f64 / 1e9) * fps) as f32;
            let p = tr.keyframes[i].value.as_vec3i().unwrap_or([0, 0, 0]);
            let yaw = ro.keyframes[i]
                .value
                .as_quat_q30()
                .map(q30_to_yaw_deg)
                .unwrap_or(0.0) as f32;
            let s = sc.keyframes[i]
                .value
                .as_scale_q16()
                .map(|v| v[0] as f64 / Q16_ONE)
                .unwrap_or(1.0) as f32;
            rows.push((
                frame,
                (p[0] as f64 / 10.0) as f32,
                (RIG_ROOT_Y_CM + (p[1] as f64 - first_y) / 10.0) as f32,
                ((p[2] as f64 - first_z) / 10.0) as f32,
                yaw,
                s,
            ));
        }
        let put = |clip: &mut Clip, ch: usize, col: usize| {
            for r in &rows {
                let v = match col {
                    1 => r.1,
                    2 => r.2,
                    3 => r.3,
                    4 => r.4,
                    _ => r.5,
                };
                clip.channels[ch].keys.push(Key::new(r.0, v, Interp::Linear));
            }
        };
        put(&mut clip, CH_ROOT_X, 1);
        put(&mut clip, CH_ROOT_Y, 2);
        put(&mut clip, CH_ROOT_Z, 3);
        put(&mut clip, CH_BODY_YAW, 4);
        put(&mut clip, CH_SQUASH, 5);
        // 关键姿势标签：起 / 弹起 / 落回（取首、最高、末三键的帧）。
        if let (Some(a), Some(b)) = (rows.first(), rows.last()) {
            let peak = rows
                .iter()
                .max_by(|p, q| p.2.partial_cmp(&q.2).unwrap_or(std::cmp::Ordering::Equal))
                .map(|r| r.0)
                .unwrap_or(a.0);
            clip.pose_tags.push((a.0, "起"));
            if peak > a.0 + 0.5 && peak < b.0 - 0.5 {
                clip.pose_tags.push((peak, "弹起"));
            }
            clip.pose_tags.push((b.0, "落回"));
        }
        clip
    }
}

impl CameraClipData {
    pub fn track_count(&self) -> usize {
        self.clip.tracks().len()
    }

    pub fn keyframe_count(&self) -> usize {
        self.clip.tracks().iter().map(|t| t.keyframes.len()).sum()
    }

    pub fn validated(&self) -> bool {
        self.clip.validate().is_ok()
    }

    /// 用内核 `AnimationClip::sample` 在序列时间 `seq_t_s` 采样镜头姿态。
    pub fn sample(&self, seq_t_s: f64) -> Option<CameraSample> {
        let local = (seq_t_s - self.start_s).clamp(0.0, self.duration_s);
        let pose = self.clip.sample(sec_to_ns(local), LoopMode::Once).ok()?;
        let target_mm = pose.get(self.entity, &TrackProperty::Translation)?.as_vec3i()?;
        let yaw_deg = pose
            .get(self.entity, &TrackProperty::Component(CAM_YAW.to_string()))?
            .as_f64()?;
        let pitch_deg = pose
            .get(self.entity, &TrackProperty::Component(CAM_PITCH.to_string()))?
            .as_f64()?;
        let distance_mm = pose
            .get(self.entity, &TrackProperty::Component(CAM_DIST.to_string()))?
            .as_f64()?;
        Some(CameraSample {
            target_mm,
            yaw_deg,
            pitch_deg,
            distance_mm,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_real_asset_and_builds_valid_kernel_clips() {
        let p = AnimProject::load_default().expect("工程动画资产应能读出来");
        assert_eq!(p.schema, "trit-animation 1");
        assert!(p.errors.is_empty(), "解析错误：{:?}", p.errors);
        assert_eq!(p.tracks.len(), 3, "三条轨：骨骼 / 变换 / 镜头");
        assert_eq!(p.skeleton_clip_count(), 3);
        let (clips, tracks, keys) = p.kernel_totals();
        assert_eq!((clips, tracks, keys), (2, 7, 35), "2 个内核剪辑：3+4 轨、5×3+5×4 键");

        let t = p.transform().expect("transform 轨");
        assert_eq!((t.id, t.start_s, t.duration_s), (5, 0.4, 5.2));
        assert!(t.validated());
        assert_eq!(t.clip.duration_ns(), 5_200_000_000);
        assert_eq!(t.clip.markers().len(), 2);
        // 首键：位置 (0,1600,-6800) / 偏航 -18° / 缩放 1.5
        let s0 = t.sample(0.4).unwrap();
        assert_eq!(s0.pos_mm, [0, 1600, -6800]);
        assert!((s0.yaw_deg + 18.0).abs() < 1e-4, "yaw0 = {}", s0.yaw_deg);
        assert!((s0.scale - 1.5).abs() < 1e-3, "scale0 = {}", s0.scale);
        // 第二键（序列 0.4 + 1.3 = 1.7s）：位置 (0,1880,-6800) / 偏航 6° / 缩放 1.68
        let s1 = t.sample(1.7).unwrap();
        assert_eq!(s1.pos_mm, [0, 1880, -6800]);
        assert!((s1.yaw_deg - 6.0).abs() < 1e-4, "yaw1 = {}", s1.yaw_deg);
        assert!((s1.scale - 1.68).abs() < 2e-3, "scale1 = {}", s1.scale);
        // 线性段中点：位置 Y 在 1600→1880 正中 = 1740mm，偏航 -18→6 正中 = -6°
        let mid = t.sample(0.4 + 0.65).unwrap();
        assert!((mid.pos_mm[1] - 1740).abs() <= 1, "mid y = {}", mid.pos_mm[1]);
        assert!((mid.yaw_deg + 6.0).abs() < 1e-3, "mid yaw = {}", mid.yaw_deg);
        // 末键之后夹末键：(0,1600,-6800) / -18° / 1.5
        let s_end = t.sample(99.0).unwrap();
        assert_eq!(s_end.pos_mm, [0, 1600, -6800]);
        assert!((s_end.yaw_deg + 18.0).abs() < 1e-4);

        let c = p.camera().expect("camera 轨");
        assert_eq!((c.id, c.start_s, c.duration_s), (7, 0.0, 8.0));
        assert!(c.validated());
        assert_eq!(c.track_count(), 4);
        assert_eq!(c.keyframe_count(), 20);
        let c0 = c.sample(0.0).unwrap();
        assert_eq!(c0.target_mm, [0, 1600, -6800]);
        assert!((c0.yaw_deg - 0.0).abs() < 1e-6 && (c0.pitch_deg).abs() < 1e-6);
        assert!((c0.distance_mm - 5200.0).abs() < 1e-3);
        let c1 = c.sample(2.4).unwrap();
        assert!((c1.yaw_deg - 34.0).abs() < 1e-6);
        assert!((c1.pitch_deg + 12.0).abs() < 1e-6);
        assert!((c1.distance_mm - 5700.0).abs() < 1e-3);
    }

    #[test]
    fn sync_from_editor_clip_is_noop_until_edited_then_writes_back() {
        let mut p = AnimProject::load_default().unwrap();
        // 没改过 → 不写盘
        let clip = p.transform().unwrap().editor_clip();
        assert_eq!(p.sync_from_editor_clip(&clip), Ok(false));

        // 写到临时文件里测
        let dir = std::env::temp_dir().join("trit-anim-sync-test");
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join("studio_sequence.motion.json");
        let orig_text = std::fs::read_to_string(&p.path).unwrap();
        std::fs::write(&tmp, &orig_text).unwrap();
        p.path = tmp.clone();

        // 改一个键：第 2 键（帧 51）根高度 120 → 130 cm（= 世界 1980mm），再把身体转向键挪 6 帧
        let mut clip = p.transform().unwrap().editor_clip();
        let k = clip.channels[CH_ROOT_Y]
            .keys
            .iter_mut()
            .find(|k| (k.frame - 51.0).abs() < 0.01)
            .unwrap();
        k.value = 130.0;
        let k = clip.channels[CH_BODY_YAW]
            .keys
            .iter_mut()
            .find(|k| (k.frame - 90.0).abs() < 0.01)
            .unwrap();
        k.frame = 96.0;
        let r = p.sync_from_editor_clip(&clip);
        assert_eq!(r, Ok(true), "编辑后应写回：{r:?}");
        // 再同步一次：已一致 → 不再写
        assert_eq!(p.sync_from_editor_clip(&clip), Ok(false));

        // 重新从磁盘读：其它字段原样、变换键按编辑更新、内核剪辑重建校验通过
        let text = std::fs::read_to_string(&tmp).unwrap();
        let p2 = AnimProject::parse(&text, tmp.clone(), text.len() as u64).unwrap();
        assert!(p2.errors.is_empty(), "{:?}", p2.errors);
        assert_eq!(p2.tracks.len(), 3);
        assert_eq!(p2.skeleton_clip_count(), 3);
        assert_eq!(p2.camera().unwrap().keyframe_count(), 20, "镜头轨原样保留");
        let t = p2.transform().unwrap();
        // 只在「身体转向」一条通道上把键 90→96：5 条身体通道关键帧的并集 = 6 帧（多了 90 与 96）
        assert_eq!(t.keys.len(), 6, "并集帧：{:?}", t.keys.iter().map(|k| k.time_s).collect::<Vec<_>>());
        assert!(t.validated());
        assert!((t.keys[1].pos_mm[1] - 1980.0).abs() < 0.02, "第 2 键高度：{}", t.keys[1].pos_mm[1]);
        assert!((t.keys[0].pos_mm[1] - 1600.0).abs() < 0.02, "首键未动");
        // 原第三键（2.6s）位置不动，只是 yaw 被采样成 1.3→2.8s 的插值
        let k26 = t.keys.iter().find(|k| (k.time_s - 2.6).abs() < 0.02).expect("2.6s 的键");
        assert!((k26.pos_mm[0] - 620.0).abs() < 0.02, "x = {}", k26.pos_mm[0]);
        let expect_yaw_26 = 6.0 + (42.0 - 6.0) * (2.6 - 1.3) / (2.8 - 1.3);
        assert!((k26.yaw_deg - expect_yaw_26).abs() < 0.05, "2.6s yaw = {}", k26.yaw_deg);
        // 身体转向键挪到帧 96（= 3.2s − 0.4s 起点 = 2.8s）→ yaw 42° 落在 2.8s 而不是 2.6s
        let ky = t.keys.iter().find(|k| (k.time_s - 2.8).abs() < 0.01).expect("挪过的键");
        assert!((ky.yaw_deg - 42.0).abs() < 0.01, "yaw = {}", ky.yaw_deg);
        let k39 = t.keys.iter().find(|k| (k.time_s - 3.9).abs() < 0.02).unwrap();
        assert!((k39.pos_mm[2] + 6920.0).abs() < 0.02, "z = {}", k39.pos_mm[2]);
        // 其余字段保留：playhead_s / looped / selected_clip / 骨骼轨
        let root: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(root["sequence"]["looped"], serde_json::json!(true));
        assert_eq!(root["sequence"]["fps"], serde_json::json!(30));
        assert_eq!(root["sequence"]["tracks"][2]["clips"][0]["kind"]["type"], serde_json::json!("camera"));
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn editor_clip_maps_kernel_keys_to_r13_channels() {
        let p = AnimProject::load_default().unwrap();
        let clip = p.transform().unwrap().editor_clip();
        assert_eq!(clip.name, EDITOR_CLIP_NAME);
        assert!(!clip.looped);
        assert_eq!(clip.base_len, 168.0, "0.4s 起 + 5.2s = 5.6s → 168 帧");
        assert_eq!(clip.len_out(), 168.0);
        for ch in [CH_ROOT_X, CH_ROOT_Y, CH_ROOT_Z, CH_BODY_YAW, CH_SQUASH] {
            assert_eq!(clip.channels[ch].keys.len(), 5, "{} 应 5 个键", clip.channels[ch].name);
        }
        // 关键帧落在 0.4s 起 + [0, 1.3, 2.6, 3.9, 5.2]s → 帧 12 / 51 / 90 / 129 / 168
        let fr: Vec<f32> = clip.channels[CH_ROOT_X].keys.iter().map(|k| k.frame).collect();
        assert_eq!(fr, vec![12.0, 51.0, 90.0, 129.0, 168.0]);
        // F51（弹起顶）：x=0cm、根高 92+28=120cm、z=0、yaw=6°、挤压 1.68×
        assert!((clip.sample(CH_ROOT_X, 51.0) - 0.0).abs() < 1e-3);
        assert!((clip.sample(CH_ROOT_Y, 51.0) - 120.0).abs() < 1e-3);
        assert!((clip.sample(CH_ROOT_Z, 51.0) - 0.0).abs() < 1e-3);
        assert!((clip.sample(CH_BODY_YAW, 51.0) - 6.0).abs() < 1e-3);
        assert!((clip.sample(CH_SQUASH, 51.0) - 1.68).abs() < 2e-3);
        // F90（第三键）：x=+62cm、基高 92cm、z=+26cm、yaw=42°、1.5×
        assert!((clip.sample(CH_ROOT_X, 90.0) - 62.0).abs() < 1e-3);
        assert!((clip.sample(CH_ROOT_Y, 90.0) - 92.0).abs() < 1e-3);
        assert!((clip.sample(CH_ROOT_Z, 90.0) - 26.0).abs() < 1e-3);
        assert!((clip.sample(CH_BODY_YAW, 90.0) - 42.0).abs() < 1e-3);
        // F129（第四键）：x=-52cm、z=-12cm、yaw=-32°、1.41×
        assert!((clip.sample(CH_ROOT_X, 129.0) + 52.0).abs() < 1e-3);
        assert!((clip.sample(CH_ROOT_Z, 129.0) + 12.0).abs() < 1e-3);
        assert!((clip.sample(CH_BODY_YAW, 129.0) + 32.0).abs() < 1e-3);
        // 姿势标签：起 / 弹起 / 落回
        assert_eq!(clip.pose_tags.len(), 3);
        assert_eq!(clip.pose_tags[1], (51.0, "弹起"));
    }

    #[test]
    fn update_camera_clip_writes_back_validates_and_rebuilds_kernel_clip() {
        let mut p = AnimProject::load_default().unwrap();
        let dir = std::env::temp_dir().join("trit-anim-camera-write-test");
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join("studio_sequence.motion.json");
        let orig_text = std::fs::read_to_string(&p.path).unwrap();
        std::fs::write(&tmp, &orig_text).unwrap();
        p.path = tmp.clone();

        let cam = p.camera().unwrap().clone();
        assert_eq!(cam.id, 7);
        let mut keys = cam.keys.clone();
        assert_eq!(keys.len(), 5);
        keys[0].yaw_deg = 12.5;
        keys[0].target_mm[0] = 120.0;
        keys[2].distance_mm = 6100.0;
        keys[4].time_s = 7.9;
        // 没改 → 不写盘
        assert_eq!(p.update_camera_clip(7, 0.0, 8.0, &cam.keys), Ok(false));
        // 改起点 / 时长 + 键值 → 写盘并重建内核剪辑
        let r = p.update_camera_clip(7, 0.1, 7.9, &keys);
        assert_eq!(r, Ok(true), "写回镜头轨：{r:?}");
        assert_eq!(p.update_camera_clip(7, 0.1, 7.9, &keys), Ok(false), "无改动不重复写");
        let text = std::fs::read_to_string(&tmp).unwrap();
        let mut p2 = AnimProject::parse(&text, tmp.clone(), text.len() as u64).unwrap();
        assert!(p2.errors.is_empty(), "{:?}", p2.errors);
        let c2 = p2.camera().unwrap();
        assert!((c2.start_s - 0.1).abs() < 1e-9 && (c2.duration_s - 7.9).abs() < 1e-9);
        assert!(c2.validated(), "重建后的镜头剪辑应通过校验");
        assert_eq!(c2.keyframe_count(), 20);
        let s0 = c2.sample(0.1).unwrap();
        assert!((s0.yaw_deg - 12.5).abs() < 1e-3, "yaw = {}", s0.yaw_deg);
        assert_eq!(s0.target_mm[0], 120);
        let s2 = c2.sample(0.1 + 4.8).unwrap();
        assert!((s2.distance_mm - 6100.0).abs() < 0.02, "dist = {}", s2.distance_mm);
        assert_eq!(p2.tracks.len(), 3);
        assert_eq!(p2.skeleton_clip_count(), 3, "骨骼轨原样保留");
        assert_eq!(p2.transform().unwrap().id, 5, "变换轨原样保留");
        // 校验失败：重复时间 / 越界 / 超出序列时长
        let mut dup = keys.clone();
        dup[1].time_s = dup[0].time_s;
        assert!(p2.update_camera_clip(7, 0.1, 7.9, &dup).is_err());
        let mut bad = keys.clone();
        bad[0].time_s = 99.0;
        assert!(p2.update_camera_clip(7, 0.1, 7.9, &bad).is_err());
        assert!(p2.update_camera_clip(7, 0.5, 8.0, &keys).is_err());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn update_skeleton_clip_writes_back_and_rejects_invalid() {
        let mut p = AnimProject::load_default().unwrap();
        let dir = std::env::temp_dir().join("trit-anim-skel-write-test");
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join("studio_sequence.motion.json");
        let orig_text = std::fs::read_to_string(&p.path).unwrap();
        std::fs::write(&tmp, &orig_text).unwrap();
        p.path = tmp.clone();

        // 没改 → 不写盘
        assert_eq!(
            p.update_skeleton_clip(2, 2.2, 1.8, "SentinelSway", 2.0),
            Ok(false)
        );
        let r = p.update_skeleton_clip(2, 1.5, 2.0, "SentinelSwayAlt", 2.5);
        assert_eq!(r, Ok(true), "写回骨骼片段：{r:?}");
        assert_eq!(
            p.update_skeleton_clip(2, 1.5, 2.0, "SentinelSwayAlt", 2.5),
            Ok(false)
        );
        let text = std::fs::read_to_string(&tmp).unwrap();
        let mut p2 = AnimProject::parse(&text, tmp.clone(), text.len() as u64).unwrap();
        assert!(p2.errors.is_empty(), "{:?}", p2.errors);
        let sk = p2
            .tracks
            .iter()
            .flat_map(|t| t.skeleton.iter())
            .find(|s| s.id == 2)
            .unwrap();
        assert!((sk.start_s - 1.5).abs() < 1e-9 && (sk.duration_s - 2.0).abs() < 1e-9);
        assert_eq!(sk.clip_name, "SentinelSwayAlt");
        assert!((sk.source_duration_s - 2.5).abs() < 1e-9);
        let others: Vec<i64> = p2
            .tracks
            .iter()
            .flat_map(|t| t.skeleton.iter())
            .map(|s| s.id)
            .collect();
        assert_eq!(others, vec![1, 2, 3], "其它骨骼片段保留");
        assert_eq!(p2.camera().unwrap().keyframe_count(), 20, "镜头轨保留");
        // 校验失败：空动作名 / 负数 / 超出序列时长
        assert!(p2.update_skeleton_clip(2, 1.5, 2.0, "  ", 2.5).is_err());
        assert!(p2.update_skeleton_clip(2, -0.1, 2.0, "X", 2.5).is_err());
        assert!(p2.update_skeleton_clip(2, 4.0, 5.0, "X", 2.5).is_err());
        assert!(p2.update_skeleton_clip(999, 1.0, 1.0, "X", 1.0).is_err());
        let _ = std::fs::remove_file(&tmp);
    }
}