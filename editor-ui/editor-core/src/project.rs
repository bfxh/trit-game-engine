//! 工程文档模型（`project.toml` 的结构）。
//!
//! 第六轮从 `editor-app/src/persist.rs` 搬进 `editor-core`：
//! - 文档结构只依赖 `anim` 模块（同样在 `editor-core`），不依赖 egui；
//! - `Default` 用内置演示数据的常量（和 `SceneState::new() / VfxState::new() / AnimState::new()` 对齐，
//!   `editor-app` 里有测试盯着，demo 数据改了测试会红）；
//! - `from_toml / to_toml_pretty / migrate` 负责解析、序列化和 `version` 校验：
//!   比当前新的版本直接拒绝（不猜字段语义）；没写 `version`（或 0）的老档按 v1 读，缺的字段走 serde default。
//! - v2（第 29 轮）：`[vfx].clips` 存合成时间线（`VfxClipDoc` + `VfxParamsDoc`）；v1 老档缺这个字段 → `clips` 为空 →
//!   读档时按选中特效重建整层时间线。
//!
//! 索引对应关系：`visible/locked` 按实体下标（10 个实体），`clips` 按动作下标（6 个动作），
//! `channels` 固定 25 个（顺序 = `anim::DEFS`；第 9 轮从 17 扩到 25，前 17 个下标 / 语义不变，旧档缺的尾部通道读回时按默认值、无键）。实体名 / 通道名不序列化，读回时由 UI 层用内置骨架按序盖数据。

use crate::anim::{intern, AnimState, Clip, Interp, Key, Kind, Warp, HANDLE_DEFAULT};
use crate::rig3d::V3;
use crate::shell::GameRules;
use crate::skeleton::{Anchor, BoneDef, FxDef, Mode, RigId, Shape, Skeleton, Tint};
use serde::{Deserialize, Serialize};

/// 当前工程文件格式版本。
/// v2（第 29 轮）：`[vfx].clips` 存下特效合成时间线（片段表 + 每段参数）；老档没有这个字段 → 读回为空 →
/// 按选中特效重建整层时间线（和 v1 行为一致）。
pub const FORMAT_VERSION: u32 = 2;

/// 内置场景的实体数（`SceneState::new().entities.len()`）。
pub const ENTITY_COUNT: usize = 10;
/// 内置特效库的特效数（`VfxState::new().effects.len()`）。
pub const VFX_COUNT: usize = 8;

fn first_line(e: &str) -> String {
    e.lines().next().unwrap_or(e).to_string()
}

fn interp_to_u8(i: Interp) -> u8 {
    match i {
        Interp::Step => 0,
        Interp::Linear => 1,
        Interp::Smooth => 2,
    }
}

fn interp_from_u8(v: u8) -> Interp {
    match v {
        0 => Interp::Step,
        1 => Interp::Linear,
        _ => Interp::Smooth,
    }
}

// ───────────────────────────── 场景 ─────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct SceneDoc {
    pub selected: usize,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: [f32; 3],
    pub speed: f32,
    pub jump: f32,
    pub fov: f32,
    pub light_intensity: f32,
    pub hp: f32,
    pub main_cam: bool,
    pub fx_loop: bool,
    pub cast_shadow: bool,
    /// 按实体下标：显隐 / 锁定
    pub visible: Vec<bool>,
    pub locked: Vec<bool>,
}

impl Default for SceneDoc {
    fn default() -> Self {
        Self {
            selected: 3, // 玩家
            pos: [1.25, 0.0, -0.75],
            rot: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            speed: 5.0,
            jump: 8.0,
            fov: 60.0,
            light_intensity: 2.0,
            hp: 30.0,
            main_cam: true,
            fx_loop: true,
            cast_shadow: true,
            visible: vec![true; ENTITY_COUNT],
            locked: vec![false; ENTITY_COUNT],
        }
    }
}

// ───────────────────────────── 特效 ─────────────────────────────

/// 一个时间线片段上的发射器 / 粒子 / 材质参数（`vfx_render::VfxParams` 的存档版，字段一一对应）。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct VfxParamsDoc {
    pub color: [u8; 3],
    pub hue: f32,
    pub sat: f32,
    pub warm: f32,
    /// 地面位置偏移（米）：X 向右、Z 向远处（0, 0 = 舞台中央）——第 30 轮起
    pub ox: f32,
    pub oz: f32,
    /// 整体缩放倍率（1 = 原大小）——第 30 轮起
    pub scale: f32,
    /// 水平旋转角度（度，-180..180）——第 64 轮起
    pub rot: f32,
    /// 材质混合（0 加色 · 1 滤色 · 2 叠加 · 3 正常）——第 31 轮起
    pub blend: u8,
    /// 高光色（RGB）与高光强度（0 = 原样，1 = 完全用高光色）——第 31 轮起
    pub hi: [u8; 3],
    pub hi_amt: f32,
    pub shape: usize,
    pub radius: f32,
    pub rate: f32,
    pub lifetime: f32,
    pub speed_p: f32,
    pub size: f32,
    pub count: f32,
    pub brightness: f32,
    pub noise: f32,
    pub turbulence: f32,
    pub gravity: f32,
    pub trail: f32,
    /// 第 53 轮 · 地面互动动效：0 关 · 1 光波 · 2 地裂 · 3 光波 + 地裂（老工程没有 → 0）
    pub floor_fx: u8,
    /// 地面动效延迟（秒，0..=3）与半径（米，0.6..=6）与强度（0.2..=2）
    pub floor_delay: f32,
    pub floor_radius: f32,
    pub floor_power: f32,
    /// 第 54 轮 · 地面动效颜色（[0,0,0] = 自动跟随主色；外部特效默认取贴图主色）
    pub floor_tint: [u8; 3],
    /// 第 67 轮 · 内容拆分的材质裁切矩形 [u0,v0,u1,v1]（默认整张）
    pub uv_crop: [f32; 4],
    /// 模拟一遍的时长（秒）
    pub dur: f32,
}

impl Default for VfxParamsDoc {
    fn default() -> Self {
        Self {
            color: [255, 150, 60],
            hue: 0.0,
            sat: 1.0,
            warm: 0.0,
            ox: 0.0,
            oz: 0.0,
            scale: 1.0,
            rot: 0.0,
            blend: 0,
            hi: [255, 250, 235],
            hi_amt: 0.0,
            shape: 0,
            radius: 0.35,
            rate: 60.0,
            lifetime: 0.80,
            speed_p: 2.40,
            size: 0.12,
            count: 120.0,
            brightness: 1.4,
            noise: 0.35,
            turbulence: 0.20,
            gravity: -0.40,
            trail: 0.30,
            floor_fx: 0,
            floor_delay: 0.0,
            floor_radius: 2.4,
            floor_power: 1.0,
            uv_crop: [0.0, 0.0, 1.0, 1.0],
            floor_tint: [0, 0, 0],
            dur: 2.40,
        }
    }
}

/// 片段参数关键帧（第 40 轮）：prop 0 强度 · 1 大小 · 2 色相 · 3 亮度；t = 相对片段起点的秒。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default)]
pub struct VfxKeyDoc {
    pub prop: u8,
    pub t: f32,
    pub v: f32,
}

/// 第 79 轮 · 换贴图的序列帧图集配置：把一张图按 `cols × rows` 网格切成帧。
/// `fps == 0` = 不按网格播放（显示第一帧 / 静态整张）；`frames == 0` = 用满 cols×rows 格；
/// `frames > 0` = 只用前 N 格（末行不满的图集）。默认 1×1 / 0 fps（整张静态）。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct TexSheetCfg {
    pub cols: u32,
    pub rows: u32,
    pub fps: f32,
    pub frames: u32,
}

impl Default for TexSheetCfg {
    fn default() -> Self {
        Self { cols: 1, rows: 1, fps: 0.0, frames: 0 }
    }
}

impl TexSheetCfg {
    /// 夹到合法范围：列 / 行 1–32，帧率 0–60（非法按 0），帧数 0..=cols×rows。
    pub fn clamped(self) -> Self {
        let cols = self.cols.clamp(1, 32);
        let rows = self.rows.clamp(1, 32);
        let fps = if self.fps.is_finite() { self.fps.clamp(0.0, 60.0) } else { 0.0 };
        let total = cols.saturating_mul(rows);
        let frames = self.frames.min(total);
        Self { cols, rows, fps, frames }
    }
    /// 是否按网格切帧（列或行 > 1）。
    pub fn is_sheet(self) -> bool {
        let c = self.clamped();
        c.cols > 1 || c.rows > 1
    }
    /// 实际参与播放的帧数（1 = 静态单张）。
    pub fn frame_count(self) -> u32 {
        let c = self.clamped();
        if c.frames > 0 { c.frames } else { c.cols.saturating_mul(c.rows) }.max(1)
    }
    /// 是否网格动画（多帧且 fps > 0）。
    pub fn is_animated(self) -> bool {
        let c = self.clamped();
        c.is_sheet() && c.fps > 0.0 && c.frame_count() > 1
    }
}

/// 时间线上的一个组件片段（第 29 轮起随工程落盘）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct VfxClipDoc {
    /// 特效 key（`fire.effect` …，与编辑器的 8 套特效一一对应）
    pub kind: String,
    /// 组件层名（该特效层表里的名字）
    pub layer: String,
    pub start: f32,
    pub dur: f32,
    pub offset: f32,
    pub params: VfxParamsDoc,
    /// 淡入 / 淡出时长（秒）——第 33 轮起随工程落盘；0 = 只留 60 ms 硬边打底
    pub fade_in: f32,
    pub fade_out: f32,
    /// 片段内部播放速度（倍）——第 34 轮起随工程落盘；1.0 = 原速（老工程没有这个字段 → 1.0）
    pub speed: f32,
    /// 速度曲线——第 36 轮起随工程落盘：0 匀速 · 1 渐快 · 2 渐慢 · 3 缓入缓出（老工程 → 0）
    pub curve: u8,
    /// 倒放——第 36 轮起随工程落盘：true = 片段从尾播到头（老工程 → false）
    pub reverse: bool,
    /// 淡入淡出曲线——第 38 轮起随工程落盘：0 平滑 · 1 线性 · 2 缓起 · 3 缓落（老工程 → 0）
    pub fade_curve: u8,
    /// 第 40 轮：淡出曲线单独设置（None = 跟随 fade_curve；Some(0..3) = 独立曲线）
    pub fade_out_curve: Option<u8>,
    /// 第 40 轮：锁定（锁住后不能拖动 / 裁剪 / 分割 / 删除）
    pub locked: bool,
    /// 第 40 轮：打组编号（0 = 未打组；同号片段拖动时一起走）
    pub group: u32,
    /// 第 40 轮：参数关键帧（强度 / 大小 / 色相 / 亮度）
    pub keys: Vec<VfxKeyDoc>,
    /// 第 78 轮 · 换贴图：这个片段用用户指定的 PNG 贴图替代原材质（空 = 原贴图）
    pub tex_override: String,
    /// 第 79 轮 · 自定义贴图的序列帧图集配置（1×1 / 0 fps = 整张静态）
    pub tex_sheet: TexSheetCfg,
}

impl Default for VfxClipDoc {
    fn default() -> Self {
        Self {
            kind: "fire.effect".to_string(),
            layer: String::new(),
            start: 0.0,
            dur: 1.2,
            offset: 0.0,
            params: VfxParamsDoc::default(),
            fade_in: 0.0,
            fade_out: 0.0,
            speed: 1.0,
            curve: 0,
            reverse: false,
            fade_curve: 0,
            fade_out_curve: None,
            locked: false,
            group: 0,
            keys: Vec::new(),
            tex_override: String::new(),
            tex_sheet: TexSheetCfg::default(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct VfxDoc {
    pub selected: usize,
    pub looping: bool,
    pub speed: f32,
    /// 右侧调色滑块（主色 / 色相偏移 / 饱和度 / 冷暖）——第 29 轮起随工程落盘
    pub color: [u8; 3],
    pub hue: f32,
    pub sat: f32,
    pub warm: f32,
    pub shape: usize,
    pub radius: f32,
    pub rate: f32,
    pub lifetime: f32,
    pub speed_p: f32,
    pub size: f32,
    pub count: f32,
    pub brightness: f32,
    pub noise: f32,
    pub turbulence: f32,
    pub gravity: f32,
    pub trail: f32,
    /// 合成时间线（空 = 没存过 → 读档时按选中特效重建整层）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<VfxClipDoc>,
    /// 第 40 轮：自动交叉淡化 / 展开式交叉淡化用的过渡时长（秒）
    pub xfade_secs: f32,
    /// 第 40 轮：循环播放区间（入点 / 出点，单位秒；loop_b <= loop_a + 0.05 视为未设区间）
    pub loop_a: f32,
    pub loop_b: f32,
}

impl Default for VfxDoc {
    fn default() -> Self {
        Self {
            selected: 0, // 火焰
            looping: true,
            speed: 1.0,
            color: [255, 150, 60],
            hue: 0.0,
            sat: 1.0,
            warm: 0.0,
            shape: 0, // 球体
            radius: 0.35,
            rate: 60.0,
            lifetime: 0.80,
            speed_p: 2.40,
            size: 0.12,
            count: 120.0,
            brightness: 1.4,
            noise: 0.35,
            turbulence: 0.20,
            gravity: -0.40,
            trail: 0.30,
            clips: Vec::new(),
            xfade_secs: 0.30,
            loop_a: 0.0,
            loop_b: 0.0,
        }
    }
}

// ───────────────────────────── 动画 / 剪辑 ─────────────────────────────

/// 一个关键帧：f 帧号（源帧，可亚帧）/ v 值 / i 缓动（0 Step · 1 Linear · 2 Smooth）
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct KeyDoc {
    pub f: f32,
    pub v: f32,
    pub i: u8,
    /// 自定义缓动手柄 `[帧比例, 值空间偏移]`（只有改过才写进文件；缺省 = 默认 (1/3, 0)，旧档照常读。
    /// 第八轮起值分量改为值空间绝对偏移，不再除以两键 Δ值）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oh: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ih: Option<[f32; 2]>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ChannelDoc {
    pub keys: Vec<KeyDoc>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct WarpDoc {
    pub from: f32,
    pub to: f32,
    pub factor: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ClipDoc {
    pub looped: bool,
    pub warps: Vec<WarpDoc>,
    /// 通道关键帧（第 i 列 = 骨架 `defs[i]`；人形 25 列，四臂 32 列，载具 16 列，自定义骨架任意列）
    pub channels: Vec<ChannelDoc>,
    /// 第十一轮：动作名 / 基准长度 / 关键姿势标签（只有自定义 / 导入骨架的动作才可能改名或改长度；
    /// 缺省 = 不写进文件，读回时保留按骨架模板生成的名字与长度，旧档格式不变）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_len: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<(f32, String)>,
}

impl ClipDoc {
    /// 从内存里的动作拍一份文档（关键帧的 `selected` 不存）。
    pub fn from_clip(c: &Clip) -> Self {
        Self {
            looped: c.looped,
            warps: c
                .warps
                .iter()
                .map(|w| WarpDoc {
                    from: w.from,
                    to: w.to,
                    factor: w.factor,
                })
                .collect(),
            name: Some(c.name.to_string()),
            base_len: Some(c.base_len),
            tags: c.pose_tags.iter().map(|(f, s)| (*f, s.to_string())).collect(),
            channels: c
                .channels
                .iter()
                .map(|ch| ChannelDoc {
                    keys: ch
                        .keys
                        .iter()
                        .map(|k| KeyDoc {
                            f: k.frame,
                            v: k.value,
                            i: interp_to_u8(k.interp),
                            oh: if k.out_h == HANDLE_DEFAULT { None } else { Some(k.out_h) },
                            ih: if k.in_h == HANDLE_DEFAULT { None } else { Some(k.in_h) },
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    /// 把文档盖回一个已有的动作骨架（通道数 / 名字 / 默认值不动，只换循环开关、变速段、关键帧）。
    /// 关键帧读回后按帧号重排、选中态清空。
    pub fn apply_to(&self, clip: &mut Clip) {
        clip.looped = self.looped;
        if let Some(n) = &self.name {
            let n = n.trim();
            if !n.is_empty() {
                clip.name = intern(n.to_string());
            }
        }
        if let Some(bl) = self.base_len {
            if bl.is_finite() && bl >= 0.05 {
                clip.base_len = bl;
            }
        }
        if !self.tags.is_empty() {
            clip.pose_tags = self
                .tags
                .iter()
                .map(|(f, s)| (*f, intern(s.clone())))
                .collect();
        }
        clip.warps = self
            .warps
            .iter()
            .map(|w| Warp {
                from: w.from,
                to: w.to,
                factor: w.factor,
            })
            .collect();
        for (chi, chd) in self.channels.iter().enumerate() {
            if chi >= clip.channels.len() {
                break;
            }
            let ch = &mut clip.channels[chi];
            ch.keys = chd
                .keys
                .iter()
                .map(|k| {
                    let mut key = Key::new(k.f, k.v, interp_from_u8(k.i));
                    if let Some(h) = k.oh {
                        key.out_h = h;
                    }
                    if let Some(h) = k.ih {
                        key.in_h = h;
                    }
                    key
                })
                .collect();
            ch.keys
                .sort_by(|x, y| x.frame.partial_cmp(&y.frame).unwrap_or(std::cmp::Ordering::Equal));
        }
    }
}

impl Default for ClipDoc {
    fn default() -> Self {
        Self::from_clip(&AnimState::new().clips[0])
    }
}

// ───────────────────────────── 自定义骨架（第十一轮） ─────────────────────────────

/// 通道定义文档：`ChannelDef = (名字, 类型, 默认值, 单位, 最小, 最大)` 的具名字段版。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ChannelDefDoc {
    pub name: String,
    pub kind: Kind,
    pub default: f32,
    pub unit: String,
    pub min: f32,
    pub max: f32,
}

/// 一根骨的文档（字段和 `skeleton::BoneDef` 一一对应，只是字符串改成拥有所有权的 `String`）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct BoneDoc {
    pub id: String,
    pub name: String,
    pub parent: Option<usize>,
    pub mode: Mode,
    pub anchor: Anchor,
    pub offset: V3,
    pub len: f32,
    pub dir: V3,
    pub capsule_w: f32,
    pub ball: f32,
    pub ball_at_tip: bool,
    pub ball_tint: Tint,
    pub shape: Shape,
    pub tint: Tint,
    pub visor: bool,
}

impl BoneDoc {
    fn from_bone(b: &BoneDef) -> Self {
        Self {
            id: b.id.to_string(),
            name: b.name.to_string(),
            parent: b.parent,
            mode: b.mode,
            anchor: b.anchor,
            offset: b.offset,
            len: b.len,
            dir: b.dir,
            capsule_w: b.capsule_w,
            ball: b.ball,
            ball_at_tip: b.ball_at_tip,
            ball_tint: b.ball_tint,
            shape: b.shape,
            tint: b.tint,
            visor: b.visor,
        }
    }
    fn to_bone(&self) -> BoneDef {
        let mut b = BoneDef::new(
            intern(self.id.clone()),
            intern(self.name.clone()),
            self.parent,
            self.mode,
        );
        b.anchor = self.anchor;
        b.offset = self.offset;
        b.len = self.len;
        b.dir = self.dir;
        b.capsule_w = self.capsule_w;
        b.ball = self.ball;
        b.ball_at_tip = self.ball_at_tip;
        b.ball_tint = self.ball_tint;
        b.shape = self.shape;
        b.tint = self.tint;
        b.visor = self.visor;
        b
    }
}

/// 第十一轮：自定义骨架的完整存档（`[anim.custom]`）。只有 `rig = "custom"` 的工程才写它。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct SkelDoc {
    /// 来源："humanoid" / "four_arm" / "tank" / "custom"（glTF 导入或读档后再存）
    pub origin: String,
    pub name: String,
    pub squash_ch: Option<usize>,
    pub hit_ch: Option<usize>,
    pub fx_ch: Option<usize>,
    pub tip_bone: Option<usize>,
    pub fx_ribbon: bool,
    pub view_y: f32,
    pub default_channel: usize,
    pub defs: Vec<ChannelDefDoc>,
    pub bones: Vec<BoneDoc>,
    pub fx: Vec<FxDef>,
}

impl Default for SkelDoc {
    fn default() -> Self {
        Self::from_skeleton(crate::skeleton::skeleton(RigId::Humanoid), RigId::Humanoid)
    }
}

impl SkelDoc {
    /// 从内存里的骨架拍一份文档（`origin` 记来源模板 / 导入）。
    pub fn from_skeleton(sk: &Skeleton, origin: RigId) -> Self {
        Self {
            origin: origin.key().to_string(),
            name: sk.name.to_string(),
            squash_ch: sk.squash_ch,
            hit_ch: sk.hit_ch,
            fx_ch: sk.fx_ch,
            tip_bone: sk.tip_bone,
            fx_ribbon: sk.fx_ribbon,
            view_y: sk.view_y,
            default_channel: sk.default_channel,
            defs: sk
                .defs
                .iter()
                .map(|d| ChannelDefDoc {
                    name: d.0.to_string(),
                    kind: d.1,
                    default: d.2,
                    unit: d.3.to_string(),
                    min: d.4,
                    max: d.5,
                })
                .collect(),
            bones: sk.bones.iter().map(BoneDoc::from_bone).collect(),
            fx: sk.fx.clone(),
        }
    }

    /// 还原成内存里的 `Skeleton`（字符串 intern 成 `'static`）。结构不合法（没骨 / 父骨越界 / 通道越界）时返回一句人话。
    pub fn to_skeleton(&self) -> Result<Skeleton, String> {
        if self.bones.is_empty() {
            return Err("自定义骨架里一根骨都没有".into());
        }
        let nb = self.bones.len();
        let nch = self.defs.len();
        let mut bones: Vec<BoneDef> = Vec::with_capacity(nb);
        for (i, b) in self.bones.iter().enumerate() {
            if let Some(p) = b.parent {
                if p >= nb {
                    return Err(format!("骨骼 #{} 的父骨 #{} 越界（只有 {} 根骨）", i, p, nb));
                }
            }
            let mut bone = b.to_bone();
            bone.len = bone.len.max(0.0);
            if !bone.dir.x.is_finite() || !bone.dir.y.is_finite() || !bone.dir.z.is_finite() {
                bone.dir = crate::rig3d::UP;
            }
            bones.push(bone);
        }
        let defs = self
            .defs
            .iter()
            .map(|d| {
                (
                    intern(d.name.clone()),
                    d.kind,
                    d.default,
                    intern(d.unit.clone()),
                    d.min,
                    d.max,
                )
            })
            .collect::<Vec<_>>();
        let fix_ch = |c: Option<usize>| c.filter(|&c| c < nch);
        let fx = self
            .fx
            .iter()
            .filter(|f| f.bone < nb && f.ch < nch)
            .copied()
            .collect::<Vec<_>>();
        Ok(Skeleton {
            rig: RigId::Custom,
            name: intern(self.name.clone()),
            bones,
            defs,
            squash_ch: fix_ch(self.squash_ch),
            hit_ch: fix_ch(self.hit_ch),
            fx_ch: fix_ch(self.fx_ch),
            tip_bone: self.tip_bone.filter(|&b| b < nb),
            fx_ribbon: self.fx_ribbon,
            view_y: if self.view_y.is_finite() { self.view_y } else { 80.0 },
            default_channel: self.default_channel.min(nch.saturating_sub(1)),
            fx,
        })
    }

    /// 来源 key → `RigId`（"custom" 表示导入 / 未知来源）。
    pub fn origin_rig(&self) -> RigId {
        RigId::from_key(&self.origin)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AnimDoc {
    /// 第十轮：骨架模板 key（"humanoid" / "four_arm" / "tank" / "custom"）；旧工程没有这个字段 → 默认人形
    #[serde(default = "default_rig")]
    pub rig: String,
    pub cur: usize,
    /// 剪辑入点 / 出点（帧）。剪辑工作区的「入点 / 出点 / 裁剪」结果就落在这两个数上。
    pub in_f: f32,
    pub out_f: f32,
    /// 序列（剪辑拼接）顺序，元素是 clips 下标。
    pub seq: Vec<usize>,
    pub clips: Vec<ClipDoc>,
    /// 第十一轮：自定义骨架（`rig = "custom"` 时才有；内置模板为 None，不写进文件）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<SkelDoc>,
}

fn default_rig() -> String {
    "humanoid".to_string()
}

impl AnimDoc {
    pub fn from_state(a: &AnimState) -> Self {
        Self {
            rig: a.rig.key().to_string(),
            cur: a.cur,
            in_f: a.in_f,
            out_f: a.out_f,
            seq: a.seq.clone(),
            clips: a.clips.iter().map(ClipDoc::from_clip).collect(),
            custom: if a.rig == RigId::Custom {
                a.custom
                    .as_ref()
                    .map(|c| SkelDoc::from_skeleton(&c.skel, c.origin))
            } else {
                None
            },
        }
    }
}

impl Default for AnimDoc {
    fn default() -> Self {
        Self::from_state(&AnimState::new())
    }
}

// ───────────────────────────── 整份工程 ─────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ProjectDoc {
    pub version: u32,
    pub scene: SceneDoc,
    pub vfx: VfxDoc,
    pub anim: AnimDoc,
    /// v0.78.0：引擎壳对游戏工程的约束（前后端分离 / 禁止上帝对象 / 内核按需）。
    /// 老工程没有 `[rules]` → serde default 补默认值（前后端分离开、禁止上帝对象开）。
    pub rules: GameRules,
}

impl Default for ProjectDoc {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            scene: SceneDoc::default(),
            vfx: VfxDoc::default(),
            anim: AnimDoc::default(),
            rules: GameRules::default(),
        }
    }
}

impl ProjectDoc {
    /// 从 TOML 文本读工程：解析失败 / 版本过新都给一句人话。
    pub fn from_toml(text: &str) -> Result<Self, String> {
        let mut doc: ProjectDoc = toml::from_str(text)
            .map_err(|e| format!("工程文件解析失败：{}", first_line(&e.to_string())))?;
        doc.migrate()?;
        Ok(doc)
    }

    /// 版本校验 + 旧档升版。比当前新的版本拒绝读（不猜字段语义，免得把新字段默默写丢）。
    pub fn migrate(&mut self) -> Result<(), String> {
        if self.version > FORMAT_VERSION {
            return Err(format!(
                "工程文件版本过新（version = {}），当前编辑器只支持到 v{} —— 先升级编辑器",
                self.version, FORMAT_VERSION
            ));
        }
        if self.version < FORMAT_VERSION {
            // v1 之前没有 version 字段（serde 缺字段 = 0）：按 v1 读，缺的字段已经由 serde default 补齐
            self.version = FORMAT_VERSION;
        }
        self.rules.sanitize();
        Ok(())
    }

    /// 写成给人看的 TOML（保存工程用这个）。
    pub fn to_toml_pretty(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|e| format!("序列化失败：{}", first_line(&e.to_string())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_roundtrips_through_toml() {
        let d = ProjectDoc::default();
        let text = d.to_toml_pretty().unwrap();
        let back = ProjectDoc::from_toml(&text).unwrap();
        assert_eq!(back, d);
        assert_eq!(back.version, FORMAT_VERSION);
        assert_eq!(back.scene.visible.len(), ENTITY_COUNT);
        assert_eq!(back.anim.clips.len(), AnimState::new().clips.len());
        assert_eq!(back.anim.clips[0].channels.len(), crate::anim::CH_COUNT);
        assert!(text.contains("version = 2"));
    }

    #[test]
    fn partial_file_falls_back_to_demo_defaults() {
        let d = ProjectDoc::from_toml("[scene]\npos = [1.0, 2.0, 3.0]\n").unwrap();
        assert_eq!(d.scene.pos, [1.0, 2.0, 3.0]);
        assert_eq!(d.scene.fov, 60.0);
        assert_eq!(d.scene.visible, vec![true; ENTITY_COUNT]);
        assert_eq!(d.anim.clips.len(), AnimState::new().clips.len());
        assert_eq!(d.version, FORMAT_VERSION);
    }

    #[test]
    fn newer_version_is_rejected() {
        let err = ProjectDoc::from_toml("version = 99\n[scene]\nfov = 70.0\n").unwrap_err();
        assert!(err.contains("版本过新"), "{}", err);
        assert!(err.contains("99"));
    }

    #[test]
    fn old_file_without_version_is_accepted_as_current() {
        let mut d = ProjectDoc::default();
        d.scene.fov = 75.0;
        let text = d.to_toml_pretty().unwrap().replace("version = 2\n", "");
        let back = ProjectDoc::from_toml(&text).unwrap();
        assert_eq!(back.version, FORMAT_VERSION);
        assert_eq!(back.scene.fov, 75.0);
    }

    #[test]
    fn vfx_clips_roundtrip_and_old_project_reads_empty_clips() {
        // v1 老档（没有 [[vfx.clips]]）→ clips 为空，其余字段照常
        let old = "[vfx]\nselected = 3\nradius = 0.5\n";
        let d = ProjectDoc::from_toml(old).unwrap();
        assert!(d.vfx.clips.is_empty());
        assert_eq!(d.vfx.selected, 3);
        assert!((d.vfx.radius - 0.5).abs() < 1e-6);

        // 带片段的工程：往返后 kind / layer / 时间 / 参数原样回来；clips 为空时干脆不写进文件
        let mut doc = ProjectDoc::default();
        doc.vfx.clips.push(VfxClipDoc {
            kind: "magic_circle.effect".into(),
            layer: "符文圈".into(),
            start: 0.35,
            dur: 1.75,
            offset: 0.5,
            params: VfxParamsDoc {
                color: [10, 200, 255],
                hue: -42.0,
                sat: 1.6,
                warm: -0.3,
                ox: 1.25,
                oz: -0.75,
                scale: 1.6,
                blend: 2,
                hi: [120, 200, 255],
                hi_amt: 0.75,
                radius: 0.55,
                floor_fx: 3,
                floor_delay: 0.25,
                floor_radius: 3.2,
                floor_power: 1.4,
                floor_tint: [230, 91, 35],
                ..VfxParamsDoc::default()
            },
            fade_in: 0.3,
            fade_out: 0.25,
            speed: 1.5,
            curve: 1,
            reverse: true,
            fade_curve: 2,
            fade_out_curve: Some(3),
            locked: true,
            group: 2,
            keys: vec![VfxKeyDoc { prop: 0, t: 0.2, v: 0.5 }],
            ..VfxClipDoc::default()
        });
        let text = doc.to_toml_pretty().unwrap();
        assert!(text.contains("[[vfx.clips]]"), "{text}");
        assert!(text.contains("kind = \"magic_circle.effect\""));
        let back = ProjectDoc::from_toml(&text).unwrap();
        assert_eq!(back, doc);
        assert_eq!(back.vfx.clips[0].params.color, [10, 200, 255]);
        assert_eq!(back.vfx.clips[0].start, 0.35);
        // 第 30 轮：位置 / 缩放随片段落盘
        assert_eq!(back.vfx.clips[0].params.ox, 1.25);
        // 第 53 轮：地面互动动效随片段落盘
        assert_eq!(back.vfx.clips[0].params.floor_fx, 3);
        assert_eq!(back.vfx.clips[0].params.floor_delay, 0.25);
        assert_eq!(back.vfx.clips[0].params.floor_radius, 3.2);
        assert_eq!(back.vfx.clips[0].params.floor_power, 1.4);
        assert_eq!(back.vfx.clips[0].params.floor_tint, [230, 91, 35]);
        assert_eq!(back.vfx.clips[0].params.oz, -0.75);
        assert_eq!(back.vfx.clips[0].params.scale, 1.6);
        // 第 31 轮：混合模式 / 高光色 / 高光强度随片段落盘
        assert_eq!(back.vfx.clips[0].params.blend, 2);
        assert_eq!(back.vfx.clips[0].params.hi, [120, 200, 255]);
        assert!((back.vfx.clips[0].params.hi_amt - 0.75).abs() < 1e-6);
        // 第 33 轮：淡入 / 淡出随片段落盘
        assert_eq!(back.vfx.clips[0].fade_in, 0.3);
        assert_eq!(back.vfx.clips[0].fade_out, 0.25);
        assert!(text.contains("fade_in = 0.3"), "{text}");
        assert!(text.contains("fade_out = 0.25"), "{text}");
        // 第 34 轮：片段播放速度随片段落盘
        assert_eq!(back.vfx.clips[0].speed, 1.5);
        assert!(text.contains("speed = 1.5"), "{text}");
        // 第 36 轮：速度曲线 / 倒放随片段落盘
        assert_eq!(back.vfx.clips[0].curve, 1);
        assert!(back.vfx.clips[0].reverse);
        assert!(text.contains("curve = 1"), "{text}");
        assert!(text.contains("reverse = true"), "{text}");
        // 第 38 轮：淡入淡出曲线随片段落盘
        assert_eq!(back.vfx.clips[0].fade_curve, 2);
        assert!(text.contains("fade_curve = 2"), "{text}");
        // 第 40 轮：淡出独立曲线 / 锁定 / 打组 / 关键帧 / 过渡秒数 / 循环区间
        assert_eq!(back.vfx.clips[0].fade_out_curve, Some(3));
        assert!(back.vfx.clips[0].locked);
        assert_eq!(back.vfx.clips[0].group, 2);
        assert_eq!(back.vfx.clips[0].keys.len(), 1);
        assert_eq!(back.vfx.clips[0].keys[0].prop, 0);
        assert!((back.vfx.clips[0].keys[0].t - 0.2).abs() < 1e-6);
        doc.vfx.xfade_secs = 0.55;
        doc.vfx.loop_a = 0.4;
        doc.vfx.loop_b = 2.1;
        let text2 = doc.to_toml_pretty().unwrap();
        let back2 = ProjectDoc::from_toml(&text2).unwrap();
        assert!((back2.vfx.xfade_secs - 0.55).abs() < 1e-6);
        assert!((back2.vfx.loop_a - 0.4).abs() < 1e-6);
        assert!((back2.vfx.loop_b - 2.1).abs() < 1e-6);

        // 第 29 轮的老档片段没有 ox / oz / scale → 默认 0 / 0 / 1（原位置、原大小）
        let old_clip = "[[vfx.clips]]\nkind = \"fire.effect\"\nlayer = \"地面光晕\"\nstart = 0.0\ndur = 1.2\nparams = { radius = 0.4 }\n";
        let od = ProjectDoc::from_toml(old_clip).unwrap();
        assert_eq!(od.vfx.clips.len(), 1);
        assert_eq!(od.vfx.clips[0].params.ox, 0.0);
        assert_eq!(od.vfx.clips[0].params.oz, 0.0);
        assert_eq!(od.vfx.clips[0].params.scale, 1.0);
        // 老档没有 blend / hi / hi_amt → 加色、默认白热高光、原样
        assert_eq!(od.vfx.clips[0].params.blend, 0);
        assert_eq!(od.vfx.clips[0].params.hi, [255, 250, 235]);
        assert_eq!(od.vfx.clips[0].params.hi_amt, 0.0);
        assert_eq!(od.vfx.clips[0].params.radius, 0.4);
        // 老档没有 fade_in / fade_out → 默认 0（只留 60 ms 硬边打底）
        assert_eq!(od.vfx.clips[0].fade_in, 0.0);
        assert_eq!(od.vfx.clips[0].fade_out, 0.0);
        // 第 34 轮：老档没有 speed → 默认 1.0（原速）
        assert_eq!(od.vfx.clips[0].speed, 1.0);
        // 第 36 轮：老档没有 curve / reverse → 默认 0（匀速）/ false（正向）
        assert_eq!(od.vfx.clips[0].curve, 0);
        assert!(!od.vfx.clips[0].reverse);
        // 第 38 轮：老档没有 fade_curve → 默认 0（平滑）
        assert_eq!(od.vfx.clips[0].fade_curve, 0);
        // 第 40 轮：老档没有新字段 → 淡出曲线跟随、未锁、未打组、无关键帧、过渡 0.3 s
        assert_eq!(od.vfx.clips[0].fade_out_curve, None);
        assert!(!od.vfx.clips[0].locked);
        assert_eq!(od.vfx.clips[0].group, 0);
        assert!(od.vfx.clips[0].keys.is_empty());
        assert!((od.vfx.xfade_secs - 0.30).abs() < 1e-6);

        // 默认工程（clips 空）不写 [[vfx.clips]]
        let plain = ProjectDoc::default().to_toml_pretty().unwrap();
        assert!(!plain.contains("[[vfx.clips]]"));
    }

    #[test]
    fn clip_doc_roundtrip_keeps_keys_and_warps() {
        let mut st = AnimState::new();
        st.clips[2].warps.push(Warp { from: 3.0, to: 9.0, factor: 0.5 });
        st.clips[2].channels[5].keys[0].value += 12.5;
        let cd = ClipDoc::from_clip(&st.clips[2]);
        let mut other = AnimState::new();
        cd.apply_to(&mut other.clips[2]);
        assert_eq!(other.clips[2].warps.len(), 1);
        assert!((other.clips[2].warps[0].factor - 0.5).abs() < 1e-6);
        assert!((other.clips[2].channels[5].keys[0].value - st.clips[2].channels[5].keys[0].value).abs() < 1e-6);
        // 读回后全部未选中、按帧号有序
        assert!(other.clips[2].channels.iter().all(|c| c.keys.iter().all(|k| !k.selected)));
        for ch in &other.clips[2].channels {
            assert!(ch.keys.windows(2).all(|w| w[0].frame <= w[1].frame));
        }
    }

    #[test]
    fn custom_ease_handles_roundtrip_and_default_omitted() {
        let d = ProjectDoc::default();
        let text = d.to_toml_pretty().unwrap();
        // 默认手柄不进文件（旧档格式不变）
        assert!(!text.contains("oh ="), "default handles should not be serialized");
        let mut st = AnimState::new();
        let k = &mut st.clips[3].channels[5].keys[1];
        k.interp = Interp::Smooth;
        k.out_h = [0.8, 0.6];
        k.in_h = [0.2, -0.3];
        let mut other = AnimState::new();
        ClipDoc::from_clip(&st.clips[3]).apply_to(&mut other.clips[3]);
        let back = &other.clips[3].channels[5].keys[1];
        assert_eq!(back.out_h, [0.8, 0.6]);
        assert_eq!(back.in_h, [0.2, -0.3]);
        assert!(back.has_custom_handles());
        // 存 → 读 往返后手柄还在
        let mut doc = ProjectDoc::default();
        doc.anim = AnimDoc::from_state(&st);
        let text = doc.to_toml_pretty().unwrap();
        assert!(text.contains("oh = ["), "custom handle should be serialized");
        let back_doc = ProjectDoc::from_toml(&text).unwrap();
        assert_eq!(back_doc, doc);
    }

    #[test]
    fn move_seq_reorders_and_is_undoable() {
        let mut st = AnimState::new();
        let before = st.seq.clone();
        let msg = st.move_seq(0, 2);
        assert!(msg.contains("移到第 3 位"), "{}", msg);
        assert_eq!(st.seq.len(), before.len());
        assert_eq!(st.seq[2], before[0]);
        assert!(st.undo());
        assert_eq!(st.seq, before);
        // 越界 / 原地移动无副作用
        assert!(st.move_seq(9, 0).is_empty());
        assert!(st.move_seq(1, 1).is_empty());
        assert_eq!(st.undo_stack.len(), 0);
    }

    #[test]
    fn custom_skeleton_and_clip_meta_roundtrip_through_toml() {
        let mut st = AnimState::new();
        st.switch_to_custom();
        st.add_bone(7);
        // 改一根骨的字段 + 给动作改个名 / 改长度
        {
            let c = st.custom.as_mut().unwrap();
            c.skel.bones[7].len = 66.0;
            c.skel.bones[7].name = crate::anim::intern("加长剑");
            c.skel.fx.push(crate::skeleton::FxDef::new(
                crate::skeleton::FxKind::ShockRing,
                0,
                15,
            ));
        }
        st.clips[2].name = crate::anim::intern("测试动作");
        st.clips[2].base_len = 40.0;
        let mut doc = ProjectDoc::default();
        doc.anim = AnimDoc::from_state(&st);
        assert_eq!(doc.anim.rig, "custom");
        assert!(doc.anim.custom.is_some());
        assert_eq!(doc.anim.clips[2].name.as_deref(), Some("测试动作"));
        assert_eq!(doc.anim.clips[2].base_len, Some(40.0));
        let text = doc.to_toml_pretty().unwrap();
        assert!(text.contains("[anim.custom]"), "自定义骨架应写进 [anim.custom]");
        let back = ProjectDoc::from_toml(&text).unwrap();
        assert_eq!(back, doc);
        let sk = back.anim.custom.as_ref().unwrap().to_skeleton().unwrap();
        assert_eq!(sk.bones.len(), st.skeleton().bones.len());
        assert_eq!(sk.defs.len(), st.skeleton().defs.len());
        assert_eq!(sk.bones[7].name, "加长剑");
        assert!((sk.bones[7].len - 66.0).abs() < 1e-4);
        assert_eq!(sk.fx.len(), st.skeleton().fx.len());
        assert_eq!(sk.fx.last().unwrap().kind, crate::skeleton::FxKind::ShockRing);
        // 内置工程的 TOML 里不该出现 [anim.custom]
        let plain = ProjectDoc::default().to_toml_pretty().unwrap();
        assert!(!plain.contains("[anim.custom]"));
    }

    #[test]
    fn skel_doc_rejects_broken_hierarchy_with_human_message() {
        let mut sd = SkelDoc::default();
        sd.bones[3].parent = Some(999);
        let e = sd.to_skeleton().unwrap_err();
        assert!(e.contains("越界"), "{e}");
        let mut sd = SkelDoc::default();
        sd.bones.clear();
        assert!(sd.to_skeleton().unwrap_err().contains("一根骨都没有"));
    }
}
