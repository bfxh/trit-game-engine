//! 第十轮：数据驱动的通用骨架（人形剑士 / 四臂魔像 / 突击坦克）。
//!
//! 第九轮的 `rig3d.rs` 写死了「一个人形 + 一把剑」；这轮把「骨架」变成数据：
//!
//! - **骨骼 `BoneDef`**：id / 名字 / 父骨 / 静止偏移 / 长度 / 方向 / 粗细 / 形状（胶囊·球·刀片·盒子·轮盘）/ 配色 /
//!   以及**怎么动**（`Mode`：根 / 躯干累加 / 绝对肢 / 相对肢 / 自由铰链 / 固定挂点 / 随父朝向）。
//! - **通道 `ChannelDef`**：挂在哪根骨上、驱动哪个自由度（下标）——一根骨可以引用 0～N 个通道，一个通道也能被多根骨共用
//!   （比如「前轮转向」同时驱动左右前轮）。通道表不再写死 25 个：人形 25 / 四臂 32 / 载具 16。
//! - **求值 `eval(skel, pose)`**：纯数学通用 FK，返回每根骨的 `joint / tip / rot / accum_pitch / accum_yaw`。
//!   人形骨架用同一套数据复刻了第九轮 `rig3d::rig_from_pose` 的全部关节（有单测逐帧对拍），
//!   所以渲染器只需要认 `Skeleton + SkelPose`，不再认识 `Rig`。
//!
//! 坐标约定沿用第九轮：世界 X 右 / Y 上 / Z 前（角色静止面朝 +Z），单位 cm，地面 y = 0，角度一律「度」。
//! 躯干类（`Torso`）静止朝上 +Y、`pitch > 0` 向前俯；四肢（`Limb*`）静止自然下垂 −Y、`pitch > 0` 向前摆。
//!
//! 载具没有「人形」：底盘是根骨（位置 + 转向 / 俯仰 / 侧倾），四个轮子是带 `Spin`（无界自转）通道的轮盘骨，
//! 炮塔 / 炮管是挂在底盘上的铰链（炮管还有一个沿炮管轴的反冲平移通道）——同样是骨骼树 + 通道，渲染器零改动。
//!
//! 第十一轮：**内建骨 / 改骨 + glTF 导入 + 通用挂点特效表**。
//! - `RigId::Custom`：三套内置骨架只读；「复制当前骨架为自定义」后得到一份 `Skeleton` 拷贝，随便改——位置 / 长度 / 粗细 /
//!   形状 / 颜色 / 改名 / 加子骨（自动配一个摆角通道）/ 删骨（连带删掉只有它引用的通道并重排下标）。
//! - `gltf::import` 把 .gltf / .glb 的节点层级读成同一套 `Skeleton`（每个节点一根骨，子节点挂父骨末端，自带 rx/ry/rz 摆角）。
//! - `FxDef`：一根骨 + 关节/末端 + 一根触发通道 + 一种效果（刀光带 / 炮口火光 / 能量辉光 / 火花 / 冲击环）+ 缩放 / 阈值 / 颜色。
//!   内置三套骨架的默认特效表就是由它描述的，渲染器不再写死「有 ribbon 就画刀光、没 ribbon 就画炮口」。

use std::sync::OnceLock;

use crate::anim::{self, ChannelDef, Clip, Kind};
use crate::rig3d::{limb_rot, mm, mv, rx, ry, rz, torso_rot, v3, M3, V3, DOWN, FWD, ID3, UP};
use serde::{Deserialize, Serialize};

// ───────────────────────────── 骨架模板 ID ─────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RigId {
    Humanoid,
    FourArm,
    Vehicle,
    /// 第十一轮：会话内自己改 / 导入的骨架（不是内置模板；几何体存在 `AnimState::custom` 里，随工程存档）
    Custom,
}

impl Default for RigId {
    fn default() -> Self {
        RigId::Humanoid
    }
}

impl RigId {
    pub const ALL: [RigId; 3] = [RigId::Humanoid, RigId::FourArm, RigId::Vehicle];

    /// 内置模板（不含 Custom）。给 `skeleton(rig)` 用之前先过这一层。
    pub fn is_builtin(self) -> bool {
        self != RigId::Custom
    }
    /// 内置模板下标；Custom 没有静态模板，回落到 0（调用方应先用 `is_builtin` 分流）。
    pub fn index(self) -> usize {
        match self {
            RigId::Humanoid | RigId::Custom => 0,
            RigId::FourArm => 1,
            RigId::Vehicle => 2,
        }
    }
    /// 工程 / 预设里用的稳定 key。
    pub fn key(self) -> &'static str {
        match self {
            RigId::Humanoid => "humanoid",
            RigId::FourArm => "four_arm",
            RigId::Vehicle => "tank",
            RigId::Custom => "custom",
        }
    }
    pub fn from_key(s: &str) -> RigId {
        match s {
            "four_arm" | "fourarm" | "four-arm" => RigId::FourArm,
            "tank" | "vehicle" | "car" => RigId::Vehicle,
            "custom" => RigId::Custom,
            _ => RigId::Humanoid,
        }
    }
    /// 骨架模板名（Toast / 骨骼树抬头用）。
    pub fn name(self) -> &'static str {
        match self {
            RigId::Humanoid => "人形剑士",
            RigId::FourArm => "四臂魔像",
            RigId::Vehicle => "突击坦克",
            RigId::Custom => "自定义骨架",
        }
    }
    /// 骨架切换 chip 上的短名。
    pub fn short(self) -> &'static str {
        match self {
            RigId::Humanoid => "人形",
            RigId::FourArm => "四臂",
            RigId::Vehicle => "载具",
            RigId::Custom => "自己改",
        }
    }
    /// 一句话说明（tooltip）。
    pub fn tagline(self) -> &'static str {
        match self {
            RigId::Humanoid => "2 臂 2 腿 + 剑 · 25 通道（第九轮人形原样搬进通用骨架）",
            RigId::FourArm => "4 臂 2 腿 · 副剑臂 / 副手臂各 3～4 自由度 · 32 通道",
            RigId::Vehicle => "底盘 + 4 轮（自转 / 前轮转向）+ 炮塔 + 炮管（俯仰 / 后坐）· 16 通道",
            RigId::Custom => "自己改的骨架：复制模板后加骨 / 改骨 / 删骨，或导入 glTF（随工程存档）",
        }
    }
}

// ───────────────────────────── 骨骼 / 形状 ─────────────────────────────

/// 骨段配色槽位（渲染器按 `Pal3` 取色）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tint {
    Torso,
    Limb,
    /// 铜色的「第二套肢体」（四臂魔像的副臂）/ 强调部件
    Accent,
    Head,
    Joint,
    Gold,
    Blade,
    /// 深色枪铁（炮塔 / 轮盘 / 车体附件）
    Dark,
}

/// 骨头上挂的「实体形状」（除胶囊 / 球之外的额外造型）。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    None,
    /// 刀片：从关节沿骨方向画三角剑身（+ 剑脊高光 / 护手 / 柄 / 柄头），长度 = 骨头 `len`。
    Blade { half_w: f32 },
    /// 盒子：局部系 x ±w/2、y ±h/2、z ∈ [z0, z0+d]，跟着骨头一起转（车体 / 炮塔 / 炮管）。
    Box { w: f32, h: f32, d: f32, z0: f32 },
    /// 轮盘：轴 = 骨头的 `dir`（通常是 AX），圆盘加 4 根辐条；自转靠骨头 `rot` 里的 spin 角。
    Wheel { r: f32, w: f32 },
}

/// 子骨接在父骨的哪里：末端（默认）还是关节处（髋部挂在骨盆上）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    Tip,
    Joint,
}

/// 骨头怎么动（引用的都是通道下标）。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// 根：位置 = (tx, ty, tz) 通道；旋转 = ry(yaw)·rx(pitch)·rz(roll) 通道（躯干累加的起点）。
    Root {
        tx: Option<usize>,
        ty: Option<usize>,
        tz: Option<usize>,
        pitch: Option<usize>,
        yaw: Option<usize>,
        roll: Option<usize>,
    },
    /// 躯干：在父躯干的累加角上再加自己的 pitch / yaw；关节 = 父骨末端 + 自己的旋转 · offset。
    Torso { pitch: Option<usize>, yaw: Option<usize> },
    /// 绝对肢（人形手臂 / 大腿 / 小腿 / 四臂副臂）：yaw 跟最近躯干的累加角（+ rest_yaw），
    /// 旋转 = ry(yaw)·rz(abd)·rx(−pitch)；关节 = 父骨锚点 + 父旋转 · offset。
    LimbAbs {
        pitch: Option<usize>,
        abd: Option<(usize, f32)>,
        rest_yaw: f32,
    },
    /// 相对肢（前臂 / 刀 / 爪）：在自己的父骨旋转上叠 rz(abd)·rx(−pitch)。
    LimbRel { pitch: Option<usize>, abd: Option<(usize, f32)> },
    /// 自由铰链（炮塔 / 炮管 / 车轮）：在父旋转上叠 ry(ry)·rx(rx)·rz(rz)，可选沿局部方向平移（炮管后坐）。
    Plain {
        rx: Option<(usize, f32)>,
        ry: Option<(usize, f32)>,
        rz: Option<(usize, f32)>,
        slide: Option<(usize, V3)>,
    },
    /// 固定挂点：不自己转，只按父旋转摆一个 offset（肩 / 髋 / 炮口 / 天线）。
    Attach,
    /// 随父朝向，但沿固定方向伸出（脚掌 = 小腿朝向的「前方」）。
    Pivot { dir: V3 },
}

impl Tint {
    pub const ALL: [Tint; 8] = [
        Tint::Torso,
        Tint::Limb,
        Tint::Accent,
        Tint::Head,
        Tint::Joint,
        Tint::Gold,
        Tint::Blade,
        Tint::Dark,
    ];
    /// 改骨卡配色下拉里显示的中文名
    pub fn label(self) -> &'static str {
        match self {
            Tint::Torso => "躯干（暖钢）",
            Tint::Limb => "肢体（暖灰）",
            Tint::Accent => "强调（铜橙）",
            Tint::Head => "头部（亮银）",
            Tint::Joint => "关节（深褐灰）",
            Tint::Gold => "金",
            Tint::Blade => "刃（暖白）",
            Tint::Dark => "暗铁",
        }
    }
}

// ───────────────────────────── 挂点特效表（第十一轮） ─────────────────────────────

/// 挂点特效的种类。前两种是第九 / 十轮写死的「刀光带 / 炮口火光」，后三种是这轮新增的通用积木。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FxKind {
    /// 刀光带：沿剑尖历史轨迹拉半透明扇形（只对会「扫过去」的挥舞通道有意义）
    SlashRibbon,
    /// 炮口火光：两层圆形辉光 + 6 道星芒
    MuzzleFlash,
    /// 能量辉光：柔和外晕 + 亮核（常驻挂点：法阵 / 蓄力 / 引擎）
    Glow,
    /// 火花：一圈向外飞散的小线段 + 亮点
    Sparks,
    /// 冲击环：向外扩散的双层圆环（爆炸 / 落地 / 开炮）
    ShockRing,
}

impl FxKind {
    pub const ALL: [FxKind; 5] = [
        FxKind::SlashRibbon,
        FxKind::MuzzleFlash,
        FxKind::Glow,
        FxKind::Sparks,
        FxKind::ShockRing,
    ];
    pub fn label(self) -> &'static str {
        match self {
            FxKind::SlashRibbon => "刀光带",
            FxKind::MuzzleFlash => "炮口火光",
            FxKind::Glow => "能量辉光",
            FxKind::Sparks => "火花",
            FxKind::ShockRing => "冲击环",
        }
    }
    pub fn desc(self) -> &'static str {
        match self {
            FxKind::SlashRibbon => "沿骨末端的历史轨迹拉一段半透明扇形，适合剑 / 爪 / 尾刃的挥舞",
            FxKind::MuzzleFlash => "两层圆形辉光 + 6 道星芒，适合炮口 / 枪口 / 法杖尖端",
            FxKind::Glow => "柔和外晕 + 亮核，常驻挂点：法阵 / 蓄力 / 引擎喷口",
            FxKind::Sparks => "一圈向外飞散的小线段 + 亮点，适合打击点 / 受击火花 / 电焊",
            FxKind::ShockRing => "向外扩散的双层圆环，适合爆炸 / 落地 / 开炮冲击波",
        }
    }
    /// 默认颜色（RGB 0–255）
    pub fn color(self) -> [u8; 3] {
        match self {
            FxKind::SlashRibbon => [255, 214, 150],
            FxKind::MuzzleFlash => [255, 150, 60],
            FxKind::Glow => [255, 190, 110],
            FxKind::Sparks => [255, 214, 120],
            FxKind::ShockRing => [255, 226, 180],
        }
    }
    /// 默认缩放
    pub fn scale(self) -> f32 {
        match self {
            FxKind::SlashRibbon | FxKind::MuzzleFlash | FxKind::Glow => 1.0,
            FxKind::Sparks => 1.2,
            FxKind::ShockRing => 1.0,
        }
    }
    /// 刀光带只有它需要「历史轨迹」采样；其余都是当帧叠加层
    pub fn is_ribbon(self) -> bool {
        self == FxKind::SlashRibbon
    }
}

/// 一条挂点特效：哪根骨的哪里（关节 / 末端）、哪根通道超过多少触发、什么效果、多大、什么颜色。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FxDef {
    pub kind: FxKind,
    /// 挂在哪根骨上（下标；越界时渲染会钳到最后一根）
    pub bone: usize,
    /// true = 骨末端（剑尖 / 炮口 / 头顶），false = 骨关节（胸口 / 掌心 / 底盘中心）
    pub at_tip: bool,
    /// 触发通道（值是 0～1 的强度包络；> threshold 才画）
    pub ch: usize,
    pub scale: f32,
    /// 触发阈值（0～1，默认 0.03 ≈ 刚有一点就画）
    pub threshold: f32,
    /// RGB 0–255
    pub color: [u8; 3],
}

impl FxDef {
    /// 用某类特效的默认值造一条，挂到 `bone` 的末端、跟 `ch` 走。
    pub fn new(kind: FxKind, bone: usize, ch: usize) -> Self {
        Self {
            kind,
            bone,
            at_tip: true,
            ch,
            scale: kind.scale(),
            threshold: 0.03,
            color: kind.color(),
        }
    }
}

/// 一根骨头。
#[derive(Clone, Copy, Debug)]
pub struct BoneDef {
    pub id: &'static str,
    pub name: &'static str,
    pub parent: Option<usize>,
    pub mode: Mode,
    pub anchor: Anchor,
    /// 相对父骨锚点的静止偏移（父骨旋转系里，cm）
    pub offset: V3,
    pub len: f32,
    /// 静止方向（单位向量，骨局部系）：躯干 UP、四肢 DOWN、炮管 FWD、轮轴 AX
    pub dir: V3,
    /// 胶囊粗细（0 = 不画胶囊）
    pub capsule_w: f32,
    /// 关节球半径（0 = 不画球）
    pub ball: f32,
    /// 球画在末端（胸点）还是关节（默认）
    pub ball_at_tip: bool,
    pub ball_tint: Tint,
    pub shape: Shape,
    pub tint: Tint,
    /// 头部的发光面罩横缝
    pub visor: bool,
}

impl BoneDef {
    pub fn new(id: &'static str, name: &'static str, parent: Option<usize>, mode: Mode) -> Self {
        Self {
            id,
            name,
            parent,
            mode,
            anchor: Anchor::Tip,
            offset: v3(0.0, 0.0, 0.0),
            len: 0.0,
            dir: UP,
            capsule_w: 0.0,
            ball: 0.0,
            ball_at_tip: false,
            ball_tint: Tint::Joint,
            shape: Shape::None,
            tint: Tint::Limb,
            visor: false,
        }
    }
    fn offset(mut self, x: f32, y: f32, z: f32) -> Self {
        self.offset = v3(x, y, z);
        self
    }
    fn anchor(mut self, a: Anchor) -> Self {
        self.anchor = a;
        self
    }
    fn len_dir(mut self, len: f32, dir: V3) -> Self {
        self.len = len;
        self.dir = dir;
        self
    }
    fn cap(mut self, w: f32) -> Self {
        self.capsule_w = w;
        self
    }
    fn ball(mut self, r: f32) -> Self {
        self.ball = r;
        self
    }
    fn ball_tip(mut self) -> Self {
        self.ball_at_tip = true;
        self
    }
    fn ball_tint(mut self, t: Tint) -> Self {
        self.ball_tint = t;
        self
    }
    fn shape(mut self, s: Shape) -> Self {
        self.shape = s;
        self
    }
    fn tint(mut self, t: Tint) -> Self {
        self.tint = t;
        self
    }
    fn visor(mut self) -> Self {
        self.visor = true;
        self
    }
}

// ───────────────────────────── 骨架 ─────────────────────────────

#[derive(Clone, Debug)]
pub struct Skeleton {
    pub rig: RigId,
    pub name: &'static str,
    pub bones: Vec<BoneDef>,
    pub defs: Vec<ChannelDef>,
    /// 整体挤压通道（人形 / 四臂有；载具没有）
    pub squash_ch: Option<usize>,
    /// 命中帧通道 + 旧版「单特效通道 / 挂点骨 / 是否拉刀光带」（第十一轮起渲染改读 `fx` 表，这三个字段保留给旧存档 / 简化判断）
    pub hit_ch: Option<usize>,
    pub fx_ch: Option<usize>,
    pub tip_bone: Option<usize>,
    /// 是否画刀光轨迹带（载具只有炮口火光，不拉带子）
    pub fx_ribbon: bool,
    /// 镜头注视高度（cm）
    pub view_y: f32,
    /// 默认选中的通道（时间轴 / 属性栏）
    pub default_channel: usize,
    /// 第十一轮：挂点特效表（内置骨架有默认表，自定义 / 导入骨架可任意增删改）
    pub fx: Vec<FxDef>,
}

impl Skeleton {
    /// 某根骨引用到的通道下标（root 的 6 个 / 躯干 2 个 / 肢 2 个 / 铰链 4 个……）。
    pub fn channels_of_bone(&self, b: usize) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        let mut add = |c: usize| {
            if !out.contains(&c) {
                out.push(c);
            }
        };
        match self.bones[b].mode {
            Mode::Root { tx, ty, tz, pitch, yaw, roll } => {
                for c in [tx, ty, tz, pitch, yaw, roll].into_iter().flatten() {
                    add(c);
                }
            }
            Mode::Torso { pitch, yaw } => {
                for c in [pitch, yaw].into_iter().flatten() {
                    add(c);
                }
            }
            Mode::LimbAbs { pitch, abd, .. } | Mode::LimbRel { pitch, abd } => {
                if let Some(c) = pitch {
                    add(c);
                }
                if let Some((c, _)) = abd {
                    add(c);
                }
            }
            Mode::Plain { rx, ry, rz, slide } => {
                for c in [rx.map(|(i, _)| i), ry.map(|(i, _)| i), rz.map(|(i, _)| i)]
                    .into_iter()
                    .flatten()
                {
                    add(c);
                }
                if let Some((c, _)) = slide {
                    add(c);
                }
            }
            Mode::Attach | Mode::Pivot { .. } => {}
        }
        out.sort_unstable();
        out
    }

    /// 通道 → 第一根引用它的骨头（骨骼树高亮用）。
    pub fn bone_of_channel(&self, ch: usize) -> Option<usize> {
        (0..self.bones.len()).find(|&b| self.channels_of_bone(b).contains(&ch))
    }

    /// 骨骼树缩进层级（根 = 0）。
    pub fn depth(&self, b: usize) -> usize {
        let mut d = 0;
        let mut cur = self.bones[b].parent;
        while let Some(p) = cur {
            d += 1;
            cur = self.bones[p].parent;
            if d > 64 {
                break;
            }
        }
        d
    }

    // ───────────── 第十一轮：自定义骨架的内建编辑（加骨 / 删骨） ─────────────

    /// 给 `parent` 骨末端挂一根新子骨（LimbRel 摆角 12° 默认下垂、粗 7cm、球 3.2），
    /// 同时往 `defs` 末尾追加一个「新骨 · 摆角」旋转通道。返回 (新骨下标, 新通道下标)。
    /// 调用方负责往每个 Clip 里同步追加这个通道（`AnimState::add_bone` 已做）。
    pub fn push_child_bone(&mut self, parent: usize) -> Option<(usize, usize)> {
        if parent >= self.bones.len() {
            return None;
        }
        let n = self.bones.len();
        let ch = self.defs.len();
        let ch_name = anim::intern(format!("新骨 {} · 摆角", n));
        self.defs
            .push((ch_name, Kind::Rot, 0.0, "°", -180.0, 180.0));
        let id = anim::intern(format!("bone{n}"));
        let name = anim::intern(format!("新骨 {n}"));
        let mut b = BoneDef::new(
            id,
            name,
            Some(parent),
            Mode::LimbRel {
                pitch: Some(ch),
                abd: None,
            },
        );
        b.offset = v3(0.0, 0.0, 0.0);
        b.len = 16.0;
        b.dir = DOWN;
        b.capsule_w = 7.0;
        b.ball = 3.2;
        b.ball_at_tip = false;
        b.ball_tint = Tint::Joint;
        b.tint = Tint::Accent;
        b.anchor = Anchor::Tip;
        self.bones.push(b);
        Some((n, ch))
    }

    /// 删掉第 `rb` 根骨：
    /// - 根骨（没有父骨的）不能删，返回 `None`；
    /// - 它的子骨改挂到它的父骨上（子骨的 offset 不动——松手后会稍微跳一下，原型阶段接受）；
    /// - 只有它引用的通道一并删掉（多根骨共用的通道保留），挂在它身上的 `fx` 条目一并删掉；
    /// - 剩下所有骨头的 parent / Mode 通道下标 / 骨骼级引用 / fx 下标**重新编号**。
    ///
    /// 返回被删掉的通道下标（升序）；调用方据此从每个 Clip 里同步删通道（见 `AnimState::remove_bone`）。
    pub fn remove_bone(&mut self, rb: usize) -> Option<Vec<usize>> {
        let n = self.bones.len();
        if rb >= n || n <= 1 {
            return None;
        }
        let parent = self.bones[rb].parent?;
        let mine = self.channels_of_bone(rb);
        let mut used_elsewhere: Vec<usize> = Vec::new();
        for i in 0..n {
            if i != rb {
                used_elsewhere.extend(self.channels_of_bone(i));
            }
        }
        let removed: Vec<usize> = mine
            .into_iter()
            .filter(|c| !used_elsewhere.contains(c))
            .collect();
        let ch_map = |c: usize| -> Option<usize> {
            if removed.contains(&c) {
                return None;
            }
            Some(c - removed.iter().filter(|&&r| r < c).count())
        };
        let bone_map = |b: usize| -> usize {
            if b < rb {
                b
            } else {
                b - 1
            }
        };
        // 1) 子骨改挂到被删骨的父骨
        for i in 0..n {
            if i != rb && self.bones[i].parent == Some(rb) {
                self.bones[i].parent = Some(parent);
            }
        }
        // 2) 挂着这根骨 / 指着被删通道的 fx 一并删
        self.fx.retain(|f| f.bone != rb && ch_map(f.ch).is_some());
        // 3) 移骨 + 重排剩下骨头的 parent / Mode
        self.bones.remove(rb);
        for b in &mut self.bones {
            if let Some(p) = b.parent {
                b.parent = Some(bone_map(p));
            }
            remap_mode(&mut b.mode, ch_map);
        }
        // 4) 骨骼级引用
        self.squash_ch = self.squash_ch.and_then(|c| ch_map(c));
        self.hit_ch = self.hit_ch.and_then(|c| ch_map(c));
        self.fx_ch = self.fx_ch.and_then(|c| ch_map(c));
        self.tip_bone = Some(self.tip_bone.map(|b| if b == rb { parent } else { bone_map(b) }).unwrap_or(0));
        let n_after_defs = self.defs.len().saturating_sub(removed.len());
        let dc = ch_map(self.default_channel).unwrap_or(0);
        self.default_channel = dc.min(n_after_defs.saturating_sub(1));
        // 5) fx 下标
        for f in &mut self.fx {
            f.bone = bone_map(f.bone);
            f.ch = ch_map(f.ch).unwrap_or(0);
        }
        // 6) 删通道（倒序移，下标才不乱）
        for &c in removed.iter().rev() {
            if c < self.defs.len() {
                self.defs.remove(c);
            }
        }
        Some(removed)
    }
}

/// 删骨后重排 `Mode` 里引用的通道下标；被删掉的通道（理论上只有骨自己的）置 `None`。
fn remap_mode(m: &mut Mode, f: impl Fn(usize) -> Option<usize> + Copy) {
    match m {
        Mode::Root { tx, ty, tz, pitch, yaw, roll } => {
            *tx = tx.and_then(f);
            *ty = ty.and_then(f);
            *tz = tz.and_then(f);
            *pitch = pitch.and_then(f);
            *yaw = yaw.and_then(f);
            *roll = roll.and_then(f);
        }
        Mode::Torso { pitch, yaw } => {
            *pitch = pitch.and_then(f);
            *yaw = yaw.and_then(f);
        }
        Mode::LimbAbs { pitch, abd, .. } | Mode::LimbRel { pitch, abd } => {
            *pitch = pitch.and_then(f);
            *abd = abd.and_then(|(c, k)| f(c).map(|nc| (nc, k)));
        }
        Mode::Plain { rx, ry, rz, slide } => {
            *rx = rx.and_then(|(c, k)| f(c).map(|nc| (nc, k)));
            *ry = ry.and_then(|(c, k)| f(c).map(|nc| (nc, k)));
            *rz = rz.and_then(|(c, k)| f(c).map(|nc| (nc, k)));
            *slide = slide.and_then(|(c, v)| f(c).map(|nc| (nc, v)));
        }
        Mode::Attach | Mode::Pivot { .. } => {}
    }
}

pub fn skeleton(rig: RigId) -> &'static Skeleton {
    static ALL: OnceLock<Vec<Skeleton>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        vec![
            build_humanoid_skeleton(),
            build_four_arm_skeleton(),
            build_vehicle_skeleton(),
        ]
    });
    &all[rig.index()]
}

// ───────────────────────────── 人形骨架（复用第九轮尺寸） ─────────────────────────────

/// 人形骨骼（20 根）：root(骨盆) → chest(腰→胸) / neck / head / 肩×2 → 上臂 / 前臂 / 剑或手 / 髋×2 → 大腿 / 小腿 / 脚。
/// 下标是固定约定（`trail = blade` 等见 `build_humanoid_skeleton`）。
fn humanoid_bones() -> Vec<BoneDef> {
    use Mode::*;
    use Tint::*;
    let up = UP;
    let down = DOWN;
    vec![
        // 0 根 / 骨盆：位置通道 X/Y/Z + 骨盆 pitch + 身体 yaw；胶囊 骨盆→腰 19 宽，骨盆球 11.5
        BoneDef::new(
            "root",
            "骨盆 / 根",
            None,
            Root {
                tx: Some(anim::CH_ROOT_X),
                ty: Some(anim::CH_ROOT_Y),
                tz: Some(anim::CH_ROOT_Z),
                pitch: Some(anim::CH_PELVIS),
                yaw: Some(anim::CH_BODY_YAW),
                roll: None,
            },
        )
        .len_dir(20.0, up)
        .cap(19.0)
        .ball(11.5)
        .tint(Tint::Torso),
        // 1 胸：累加脊柱 pitch + 躯干扭转 yaw；胶囊 腰→胸 21 宽，胸点球 8
        BoneDef::new(
            "chest",
            "胸 / 腰",
            Some(0),
            Mode::Torso {
                pitch: Some(anim::CH_SPINE),
                yaw: Some(anim::CH_CHEST_YAW),
            },
        )
        .len_dir(26.0, up)
        .cap(21.0)
        .ball(8.0)
        .ball_tip()
        .tint(Tint::Torso),
        // 2 颈：fixed 朝向 胸→颈 12 宽 9
        BoneDef::new("neck", "颈", Some(1), Attach)
            .len_dir(12.0, up)
            .cap(9.0)
            .tint(Tint::Torso),
        // 3 头：累加头部 pitch + 头部 yaw；球 12.5 + 发光面罩（forward 11.5 / 半宽 5）
        BoneDef::new(
            "head",
            "头",
            Some(1),
            Mode::Torso {
                pitch: Some(anim::CH_HEAD),
                yaw: Some(anim::CH_HEAD_YAW),
            },
        )
        .offset(0.0, 25.0, 0.0)
        .ball(12.5)
        .tint(Head)
        .visor(),
        // 4 肩（+X 侧：持剑臂）
        BoneDef::new("sh0", "肩 · 持剑侧", Some(1), Attach)
            .offset(15.0, -1.0, 0.0)
            .ball(5.0)
            .tint(Tint::Joint),
        // 5 持剑臂 · 上段（绝对肢：yaw 跟胸、pitch 世界竖直、外展 +）
        BoneDef::new(
            "arm0_up",
            "持剑臂 · 上段",
            Some(4),
            LimbAbs {
                pitch: Some(anim::CH_ARM1_UP),
                abd: Some((anim::CH_ARM1_ABD, 1.0)),
                rest_yaw: 0.0,
            },
        )
        .len_dir(26.0, down)
        .cap(10.0)
        .tint(Limb),
        // 6 持剑臂 · 下段（相对上段；关节球 = 肘）
        BoneDef::new(
            "arm0_low",
            "持剑臂 · 下段",
            Some(5),
            LimbRel {
                pitch: Some(anim::CH_ARM1_LOW),
                abd: None,
            },
        )
        .len_dir(25.0, down)
        .cap(9.0)
        .ball(4.0)
        .tint(Limb),
        // 7 剑：相对前臂再叠一个武器挥角；关节球 = 腕 5.0；刀片形状
        BoneDef::new(
            "blade",
            "剑",
            Some(6),
            LimbRel {
                pitch: Some(anim::CH_WRIST),
                abd: None,
            },
        )
        .len_dir(66.0, down)
        .ball(5.0)
        .ball_tint(Tint::Joint)
        .shape(Shape::Blade { half_w: 3.4 })
        .tint(Blade),
        // 8 肩（−X 侧：空手臂）
        BoneDef::new("sh1", "肩 · 空手侧", Some(1), Attach)
            .offset(-15.0, -1.0, 0.0)
            .ball(5.0)
            .tint(Tint::Joint),
        // 9 空手臂 · 上段（外展 gain = −1：正数向 −X 外侧张开）
        BoneDef::new(
            "arm1_up",
            "空手臂 · 上段",
            Some(8),
            LimbAbs {
                pitch: Some(anim::CH_ARM2_UP),
                abd: Some((anim::CH_ARM2_ABD, -1.0)),
                rest_yaw: 0.0,
            },
        )
        .len_dir(25.0, down)
        .cap(9.0)
        .tint(Limb),
        // 10 空手臂 · 下段
        BoneDef::new(
            "arm1_low",
            "空手臂 · 下段",
            Some(9),
            LimbRel {
                pitch: Some(anim::CH_ARM2_LOW),
                abd: None,
            },
        )
        .len_dir(24.0, down)
        .cap(8.0)
        .ball(4.0)
        .tint(Limb),
        // 11 空手 · 腕球
        BoneDef::new("wr1", "空手 · 腕", Some(10), Attach)
            .ball(4.4)
            .tint(Tint::Joint),
        // 12 髋（+X 侧，挂在骨盆关节上）
        BoneDef::new("hip0", "髋 · 前腿侧", Some(0), Attach)
            .anchor(Anchor::Joint)
            .offset(9.0, 0.0, 0.0),
        // 13 前腿 · 大腿（绝对肢）
        BoneDef::new(
            "leg0_up",
            "前腿 · 大腿",
            Some(12),
            LimbAbs {
                pitch: Some(anim::CH_LEG1_UP),
                abd: Some((anim::CH_LEG1_ABD, 1.0)),
                rest_yaw: 0.0,
            },
        )
        .len_dir(42.0, down)
        .cap(13.0)
        .tint(Limb),
        // 14 前腿 · 小腿（也是绝对肢：角度相对竖直，同第九轮）
        BoneDef::new(
            "leg0_low",
            "前腿 · 小腿",
            Some(13),
            LimbAbs {
                pitch: Some(anim::CH_LEG1_LOW),
                abd: Some((anim::CH_LEG1_ABD, 1.0)),
                rest_yaw: 0.0,
            },
        )
        .len_dir(42.0, down)
        .cap(11.0)
        .tint(Limb),
        // 15 前脚：随小腿朝向，沿小腿局部「前方」15cm
        BoneDef::new("foot0", "前脚", Some(14), Pivot { dir: FWD })
            .len_dir(15.0, FWD)
            .cap(7.5)
            .tint(Limb),
        // 16 髋（−X 侧）
        BoneDef::new("hip1", "髋 · 后腿侧", Some(0), Attach)
            .anchor(Anchor::Joint)
            .offset(-9.0, 0.0, 0.0),
        // 17 后腿 · 大腿
        BoneDef::new(
            "leg1_up",
            "后腿 · 大腿",
            Some(16),
            LimbAbs {
                pitch: Some(anim::CH_LEG2_UP),
                abd: Some((anim::CH_LEG2_ABD, -1.0)),
                rest_yaw: 0.0,
            },
        )
        .len_dir(42.0, down)
        .cap(13.0)
        .tint(Limb),
        // 18 后腿 · 小腿
        BoneDef::new(
            "leg1_low",
            "后腿 · 小腿",
            Some(17),
            LimbAbs {
                pitch: Some(anim::CH_LEG2_LOW),
                abd: Some((anim::CH_LEG2_ABD, -1.0)),
                rest_yaw: 0.0,
            },
        )
        .len_dir(42.0, down)
        .cap(11.0)
        .tint(Limb),
        // 19 后脚
        BoneDef::new("foot1", "后脚", Some(18), Pivot { dir: FWD })
            .len_dir(15.0, FWD)
            .cap(7.5)
            .tint(Limb),
    ]
}

fn build_humanoid_skeleton() -> Skeleton {
    Skeleton {
        rig: RigId::Humanoid,
        name: RigId::Humanoid.name(),
        bones: humanoid_bones(),
        defs: anim::humanoid_defs().to_vec(),
        squash_ch: Some(anim::CH_SQUASH),
        hit_ch: Some(anim::CH_HIT),
        fx_ch: Some(anim::CH_SLASH),
        tip_bone: Some(7),
        fx_ribbon: true,
        view_y: 92.0,
        default_channel: anim::CH_ARM1_UP,
        fx: vec![FxDef::new(FxKind::SlashRibbon, 7, anim::CH_SLASH)],
    }
}

// ───────────────────────────── 四臂魔像 ─────────────────────────────

/// 四臂的 7 个追加通道（下标 25–31）：副剑臂（+X 侧，带短剑）4 个 · 副手臂（−X 侧，爪）3 个。
const FOUR_EXTRA: [ChannelDef; 7] = [
    ("副剑臂 · 上段", Kind::Rot, 28.0, "°", -200.0, 200.0),
    ("副剑臂 · 下段", Kind::Rot, 52.0, "°", -140.0, 140.0),
    ("副剑臂 · 外展", Kind::Rot, 16.0, "°", -160.0, 160.0),
    ("副剑 · 挥角", Kind::Rot, 15.0, "°", -180.0, 180.0),
    ("副手臂 · 上段", Kind::Rot, -28.0, "°", -200.0, 200.0),
    ("副手臂 · 下段", Kind::Rot, 48.0, "°", -140.0, 140.0),
    ("副手臂 · 外展", Kind::Rot, 16.0, "°", -160.0, 160.0),
];

const CH2_UP: usize = 25;
const CH2_LOW: usize = 26;
const CH2_ABD: usize = 27;
const CH2_WRIST: usize = 28;
const CH3_UP: usize = 29;
const CH3_LOW: usize = 30;
const CH3_ABD: usize = 31;

fn four_arm_defs() -> Vec<ChannelDef> {
    let mut d = anim::humanoid_defs().to_vec();
    d.extend_from_slice(&FOUR_EXTRA);
    d
}

fn build_four_arm_skeleton() -> Skeleton {
    use Anchor::Tip;
    use Mode::*;
    use Tint::*;
    let down = DOWN;
    let mut bones = humanoid_bones();
    // 20 副剑肩（+X 侧，挂在胸下方肋骨处 —— 一上一下两条手臂）
    bones.push(
        BoneDef::new("sh2", "肩 · 副剑侧", Some(1), Attach)
            .offset(13.0, -12.0, -1.0)
            .ball(4.4)
            .tint(Accent),
    );
    // 21 副剑臂 · 上段
    bones.push(
        BoneDef::new(
            "arm2_up",
            "副剑臂 · 上段",
            Some(20),
            LimbAbs {
                pitch: Some(CH2_UP),
                abd: Some((CH2_ABD, 1.0)),
                rest_yaw: 10.0,
            },
        )
        .len_dir(23.0, down)
        .cap(8.6)
        .tint(Accent),
    );
    // 22 副剑臂 · 下段
    bones.push(
        BoneDef::new(
            "arm2_low",
            "副剑臂 · 下段",
            Some(21),
            LimbRel {
                pitch: Some(CH2_LOW),
                abd: None,
            },
        )
        .len_dir(22.0, down)
        .cap(7.6)
        .ball(3.6)
        .tint(Accent),
    );
    // 23 副剑（短刀片，铜色）
    bones.push(
        BoneDef::new(
            "blade2",
            "副剑",
            Some(22),
            LimbRel {
                pitch: Some(CH2_WRIST),
                abd: None,
            },
        )
        .len_dir(52.0, down)
        .ball(4.2)
        .ball_tint(Tint::Joint)
        .shape(Shape::Blade { half_w: 2.8 })
        .tint(Accent),
    );
    // 24 副臂肩（−X 侧）
    bones.push(
        BoneDef::new("sh3", "肩 · 副手臂侧", Some(1), Attach)
            .offset(-13.0, -12.0, -1.0)
            .ball(4.4)
            .tint(Accent),
    );
    // 25 副手臂 · 上段
    bones.push(
        BoneDef::new(
            "arm3_up",
            "副手臂 · 上段",
            Some(24),
            LimbAbs {
                pitch: Some(CH3_UP),
                abd: Some((CH3_ABD, -1.0)),
                rest_yaw: -10.0,
            },
        )
        .len_dir(23.0, down)
        .cap(8.6)
        .tint(Accent),
    );
    // 26 副手臂 · 下段
    bones.push(
        BoneDef::new(
            "arm3_low",
            "副手臂 · 下段",
            Some(25),
            LimbRel {
                pitch: Some(CH3_LOW),
                abd: None,
            },
        )
        .len_dir(22.0, down)
        .cap(7.6)
        .ball(3.6)
        .tint(Accent),
    );
    // 27 副手 · 腕球
    bones.push(
        BoneDef::new("wr3", "副手 · 腕", Some(26), Attach)
            .anchor(Tip)
            .ball(3.8)
            .tint(Tint::Joint),
    );
    Skeleton {
        rig: RigId::FourArm,
        name: RigId::FourArm.name(),
        bones,
        defs: four_arm_defs(),
        squash_ch: Some(anim::CH_SQUASH),
        hit_ch: Some(anim::CH_HIT),
        fx_ch: Some(anim::CH_SLASH),
        tip_bone: Some(7),
        fx_ribbon: true,
        view_y: 92.0,
        default_channel: CH2_UP,
        fx: vec![FxDef::new(FxKind::SlashRibbon, 7, anim::CH_SLASH)],
    }
}

// ───────────────────────────── 突击坦克（载具） ─────────────────────────────

const VEH_X: usize = 0;
const VEH_Y: usize = 1;
const VEH_Z: usize = 2;
const VEH_YAW: usize = 3;
const VEH_PITCH: usize = 4;
const VEH_ROLL: usize = 5;
const VEH_TURRET: usize = 6;
const VEH_BARREL: usize = 7;
const VEH_RECOIL: usize = 8;
const VEH_W_RF: usize = 9;
const VEH_W_LF: usize = 10;
const VEH_W_RR: usize = 11;
const VEH_W_LR: usize = 12;
const VEH_STEER: usize = 13;
const VEH_HIT: usize = 14;
const VEH_FX: usize = 15;

const VEH_DEFS: [ChannelDef; 16] = [
    ("车体 X", Kind::Pos, 0.0, "cm", -240.0, 240.0),
    ("车体高度 Y", Kind::Pos, 62.0, "cm", 20.0, 160.0),
    ("车体 Z（纵深）", Kind::Pos, 0.0, "cm", -240.0, 240.0),
    ("车身转向 Yaw", Kind::Rot, 0.0, "°", -180.0, 180.0),
    ("车身俯仰 Pitch", Kind::Rot, 0.0, "°", -30.0, 30.0),
    ("车身侧倾 Roll", Kind::Rot, 0.0, "°", -30.0, 30.0),
    ("炮塔转向 Yaw", Kind::Rot, 0.0, "°", -180.0, 180.0),
    ("炮管俯仰 Pitch", Kind::Rot, 18.0, "°", -12.0, 65.0),
    ("炮管后坐", Kind::Pos, 0.0, "cm", 0.0, 24.0),
    ("右前轮 · 自转", Kind::Spin, 0.0, "°", -7200.0, 7200.0),
    ("左前轮 · 自转", Kind::Spin, 0.0, "°", -7200.0, 7200.0),
    ("右后轮 · 自转", Kind::Spin, 0.0, "°", -7200.0, 7200.0),
    ("左后轮 · 自转", Kind::Spin, 0.0, "°", -7200.0, 7200.0),
    ("前轮转向 Yaw", Kind::Rot, 0.0, "°", -35.0, 35.0),
    ("事件 · 命中帧", Kind::Event, 0.0, "", 0.0, 1.0),
    ("特效 · 炮口火光", Kind::Fx, 0.0, "", 0.0, 1.0),
];

fn build_vehicle_skeleton() -> Skeleton {
    use Anchor::Tip;
    use Mode::*;
    use Tint::*;
    let ax = v3(1.0, 0.0, 0.0);
    let fwd = FWD;
    let bones = vec![
        // 0 车体：位置 + 转向 / 俯仰 / 侧倾；96×36×190 的盒子，中心在关节处（z −95…+95）
        BoneDef::new(
            "root",
            "车体",
            None,
            Root {
                tx: Some(VEH_X),
                ty: Some(VEH_Y),
                tz: Some(VEH_Z),
                pitch: Some(VEH_PITCH),
                yaw: Some(VEH_YAW),
                roll: Some(VEH_ROLL),
            },
        )
        .shape(Shape::Box {
            w: 96.0,
            h: 36.0,
            d: 190.0,
            z0: -95.0,
        })
        .tint(Tint::Torso),
        // 1 右前轮（+X 前）：ry(steer)·rx(spin) —— 轴 = 局部 X
        BoneDef::new(
            "wheel_rf",
            "右前轮",
            Some(0),
            Plain {
                rx: Some((VEH_W_RF, 1.0)),
                ry: Some((VEH_STEER, 1.0)),
                rz: None,
                slide: None,
            },
        )
        .offset(52.0, -36.0, 66.0)
        .len_dir(0.0, ax)
        .shape(Shape::Wheel { r: 26.0, w: 16.0 })
        .tint(Dark),
        // 2 左前轮（−X 前）
        BoneDef::new(
            "wheel_lf",
            "左前轮",
            Some(0),
            Plain {
                rx: Some((VEH_W_LF, 1.0)),
                ry: Some((VEH_STEER, 1.0)),
                rz: None,
                slide: None,
            },
        )
        .offset(-52.0, -36.0, 66.0)
        .len_dir(0.0, ax)
        .shape(Shape::Wheel { r: 26.0, w: 16.0 })
        .tint(Dark),
        // 3 右后轮（不转向）
        BoneDef::new(
            "wheel_rr",
            "右后轮",
            Some(0),
            Plain {
                rx: Some((VEH_W_RR, 1.0)),
                ry: None,
                rz: None,
                slide: None,
            },
        )
        .offset(52.0, -36.0, -66.0)
        .len_dir(0.0, ax)
        .shape(Shape::Wheel { r: 26.0, w: 16.0 })
        .tint(Dark),
        // 4 左后轮
        BoneDef::new(
            "wheel_lr",
            "左后轮",
            Some(0),
            Plain {
                rx: Some((VEH_W_LR, 1.0)),
                ry: None,
                rz: None,
                slide: None,
            },
        )
        .offset(-52.0, -36.0, -66.0)
        .len_dir(0.0, ax)
        .shape(Shape::Wheel { r: 26.0, w: 16.0 })
        .tint(Dark),
        // 5 炮塔：坐在车体顶（y +20），只绕 Y 转；58×22×62 的盒子
        BoneDef::new(
            "turret",
            "炮塔",
            Some(0),
            Plain {
                rx: None,
                ry: Some((VEH_TURRET, 1.0)),
                rz: None,
                slide: None,
            },
        )
        .offset(0.0, 20.0, -10.0)
        .len_dir(0.0, fwd)
        .shape(Shape::Box {
            w: 58.0,
            h: 22.0,
            d: 62.0,
            z0: -30.0,
        })
        .tint(Limb),
        // 6 炮管：从炮塔前脸伸出；pitch 增益 −1（正数 = 抬头）；后坐 = 沿局部 −Z 平移；长 112（到炮口）
        BoneDef::new(
            "barrel",
            "炮管",
            Some(5),
            Plain {
                rx: Some((VEH_BARREL, -1.0)),
                ry: None,
                rz: None,
                slide: Some((VEH_RECOIL, v3(0.0, 0.0, -1.0))),
            },
        )
        .offset(0.0, 4.0, 30.0)
        .len_dir(112.0, fwd)
        .shape(Shape::Box {
            w: 11.0,
            h: 11.0,
            d: 104.0,
            z0: 0.0,
        })
        .tint(Tint::Torso),
        // 7 炮口制退器：挂在炮管末端，tip = 炮口点（命中环 / 火光都挂它）
        BoneDef::new("muzzle", "炮口制退器", Some(6), Attach)
            .anchor(Tip)
            .len_dir(0.0, fwd)
            .shape(Shape::Box {
                w: 19.0,
                h: 15.0,
                d: 18.0,
                z0: -9.0,
            })
            .tint(Dark),
        // 8 天线：炮塔后部一根细杆
        BoneDef::new("antenna", "天线", Some(5), Attach)
            .offset(-24.0, 12.0, -26.0)
            .len_dir(42.0, UP)
            .cap(2.2)
            .tint(Tint::Joint),
    ];
    Skeleton {
        rig: RigId::Vehicle,
        name: RigId::Vehicle.name(),
        bones,
        defs: VEH_DEFS.to_vec(),
        squash_ch: None,
        hit_ch: Some(VEH_HIT),
        fx_ch: Some(VEH_FX),
        tip_bone: Some(7),
        fx_ribbon: false,
        view_y: 40.0,
        default_channel: VEH_BARREL,
        fx: vec![FxDef::new(FxKind::MuzzleFlash, 7, VEH_FX)],
    }
}

// ───────────────────────────── 通用 FK 求值 ─────────────────────────────

#[derive(Clone, Copy, Debug)]
pub struct BonePose {
    pub joint: V3,
    pub tip: V3,
    pub rot: M3,
    pub accum_pitch: f32,
    pub accum_yaw: f32,
}

#[derive(Clone, Debug)]
pub struct SkelPose {
    pub bones: Vec<BonePose>,
    /// 整体挤压倍率（人形 / 四臂的 `CH_SQUASH`，载具恒 1）
    pub scale: f32,
}

impl SkelPose {
    pub fn root(&self) -> V3 {
        self.bones.first().map(|b| b.joint).unwrap_or(v3(0.0, 0.0, 0.0))
    }
    pub fn joint(&self, b: usize) -> V3 {
        self.bones[b].joint
    }
    pub fn tip(&self, b: usize) -> V3 {
        self.bones[b].tip
    }
    /// 挂点（剑尖 / 炮口）世界坐标。
    pub fn tip_point(&self, skel: &Skeleton) -> Option<V3> {
        skel.tip_bone.map(|b| self.bones[b].tip)
    }
}

/// 把一帧姿势（`Clip::pose` 的结果，长度 = 骨架通道数）摆成一副骨架。缺的通道按 0 处理（人形外展默认由 clip 默认值保证）。
pub fn eval(skel: &Skeleton, pose: &[f32]) -> SkelPose {
    let g = |c: Option<usize>| -> f32 { c.and_then(|i| pose.get(i).copied()).unwrap_or(0.0) };
    let gs = |c: Option<(usize, f32)>| -> f32 {
        c.map(|(i, k)| pose.get(i).copied().unwrap_or(0.0) * k)
            .unwrap_or(0.0)
    };
    let mut bones: Vec<BonePose> = Vec::with_capacity(skel.bones.len());
    for b in &skel.bones {
        let par = b.parent.map(|p| bones[p]);
        let anchor_of = |p0: &BonePose| -> V3 {
            match b.anchor {
                Anchor::Tip => p0.tip,
                Anchor::Joint => p0.joint,
            }
        };
        let bp: BonePose = match b.mode {
            Mode::Root {
                tx,
                ty,
                tz,
                pitch,
                yaw,
                roll,
            } => {
                let j = v3(g(tx), g(ty), g(tz));
                let p = g(pitch);
                let y = g(yaw);
                let r = g(roll);
                let rot = mm(ry(y), mm(rx(p), rz(r)));
                let tip = j.add(mv(rot, b.dir).mul(b.len));
                BonePose {
                    joint: j,
                    tip,
                    rot,
                    accum_pitch: p,
                    accum_yaw: y,
                }
            }
            Mode::Torso { pitch, yaw } => {
                let p0 = par.unwrap_or(BonePose {
                    joint: v3(0.0, 0.0, 0.0),
                    tip: v3(0.0, 0.0, 0.0),
                    rot: ID3,
                    accum_pitch: 0.0,
                    accum_yaw: 0.0,
                });
                let ap = p0.accum_pitch + g(pitch);
                let ay = p0.accum_yaw + g(yaw);
                let rot = torso_rot(ap, ay);
                let j = p0.tip.add(mv(rot, b.offset));
                let tip = j.add(mv(rot, b.dir).mul(b.len));
                BonePose {
                    joint: j,
                    tip,
                    rot,
                    accum_pitch: ap,
                    accum_yaw: ay,
                }
            }
            Mode::Attach | Mode::Pivot { .. } => {
                let p0 = par.unwrap_or(BonePose {
                    joint: v3(0.0, 0.0, 0.0),
                    tip: v3(0.0, 0.0, 0.0),
                    rot: ID3,
                    accum_pitch: 0.0,
                    accum_yaw: 0.0,
                });
                let j = anchor_of(&p0).add(mv(p0.rot, b.offset));
                let rot = p0.rot;
                let dir = match b.mode {
                    Mode::Pivot { dir } => dir,
                    _ => b.dir,
                };
                let tip = j.add(mv(rot, dir).mul(b.len));
                BonePose {
                    joint: j,
                    tip,
                    rot,
                    accum_pitch: p0.accum_pitch,
                    accum_yaw: p0.accum_yaw,
                }
            }
            Mode::Plain {
                rx: rx_c,
                ry: ry_c,
                rz: rz_c,
                slide,
            } => {
                let p0 = par.unwrap_or(BonePose {
                    joint: v3(0.0, 0.0, 0.0),
                    tip: v3(0.0, 0.0, 0.0),
                    rot: ID3,
                    accum_pitch: 0.0,
                    accum_yaw: 0.0,
                });
                let rot = mm(p0.rot, mm(ry(gs(ry_c)), mm(rx(gs(rx_c)), rz(gs(rz_c)))));
                let mut j = anchor_of(&p0).add(mv(p0.rot, b.offset));
                if let Some((sc, sdir)) = slide {
                    j = j.add(mv(rot, sdir.mul(g(Some(sc)))));
                }
                let tip = j.add(mv(rot, b.dir).mul(b.len));
                BonePose {
                    joint: j,
                    tip,
                    rot,
                    accum_pitch: p0.accum_pitch,
                    accum_yaw: p0.accum_yaw,
                }
            }
            Mode::LimbAbs { pitch, abd, rest_yaw } => {
                let p0 = par.unwrap_or(BonePose {
                    joint: v3(0.0, 0.0, 0.0),
                    tip: v3(0.0, 0.0, 0.0),
                    rot: ID3,
                    accum_pitch: 0.0,
                    accum_yaw: 0.0,
                });
                let j = anchor_of(&p0).add(mv(p0.rot, b.offset));
                let rot = limb_rot(g(pitch), gs(abd), p0.accum_yaw + rest_yaw);
                let tip = j.add(mv(rot, b.dir).mul(b.len));
                BonePose {
                    joint: j,
                    tip,
                    rot,
                    accum_pitch: p0.accum_pitch,
                    accum_yaw: p0.accum_yaw,
                }
            }
            Mode::LimbRel { pitch, abd } => {
                let p0 = par.unwrap_or(BonePose {
                    joint: v3(0.0, 0.0, 0.0),
                    tip: v3(0.0, 0.0, 0.0),
                    rot: ID3,
                    accum_pitch: 0.0,
                    accum_yaw: 0.0,
                });
                let j = anchor_of(&p0).add(mv(p0.rot, b.offset));
                let rot = mm(p0.rot, mm(rz(gs(abd)), rx(-g(pitch))));
                let tip = j.add(mv(rot, b.dir).mul(b.len));
                BonePose {
                    joint: j,
                    tip,
                    rot,
                    accum_pitch: p0.accum_pitch,
                    accum_yaw: p0.accum_yaw,
                }
            }
        };
        bones.push(bp);
    }
    let mut scale = 1.0f32;
    if let Some(sc) = skel.squash_ch {
        let s = pose.get(sc).copied().unwrap_or(1.0).clamp(0.55, 1.8);
        if (s - 1.0).abs() > 1e-4 {
            for bp in &mut bones {
                bp.joint = bp.joint.mul(s);
                bp.tip = bp.tip.mul(s);
            }
            scale = s;
        }
    }
    SkelPose { bones, scale }
}

// ───────────────────────────── 示例动作：四臂魔像 ─────────────────────────────

fn build_four_arm_clips() -> Vec<Clip> {
    use anim::*;
    let defs = four_arm_defs();
    vec![
        // 0 四臂待机（循环 60 帧）：四条手臂各自轻轻起伏，副臂相位略错开
        clip_from_defs(
            &defs,
            "四臂待机",
            true,
            60.0,
            &[(0.0, "循环起点"), (30.0, "呼吸中点")],
            &[
                (CH_ROOT_Y, &[(0.0, 92.0), (15.0, 91.3), (30.0, 92.6), (45.0, 91.3), (60.0, 92.0)]),
                (CH_SPINE, &[(0.0, 0.0), (15.0, 2.5), (30.0, 0.0), (45.0, -2.5), (60.0, 0.0)]),
                (CH_HEAD, &[(0.0, 0.0), (20.0, 2.0), (40.0, -2.0), (60.0, 0.0)]),
                (CH_ARM1_UP, &[(0.0, 30.0), (30.0, 27.0), (60.0, 30.0)]),
                (CH_ARM1_LOW, &[(0.0, 55.0), (30.0, 58.0), (60.0, 55.0)]),
                (CH_ARM1_ABD, &[(0.0, 12.0), (30.0, 16.0), (60.0, 12.0)]),
                (CH_ARM2_UP, &[(0.0, -20.0), (30.0, -23.0), (60.0, -20.0)]),
                (CH_ARM2_LOW, &[(0.0, 25.0), (30.0, 28.0), (60.0, 25.0)]),
                (CH_ARM2_ABD, &[(0.0, 12.0), (30.0, 15.0), (60.0, 12.0)]),
                (CH2_UP, &[(0.0, 28.0), (30.0, 25.0), (60.0, 28.0)]),
                (CH2_LOW, &[(0.0, 52.0), (30.0, 55.0), (60.0, 52.0)]),
                (CH2_ABD, &[(0.0, 16.0), (30.0, 20.0), (60.0, 16.0)]),
                (CH2_WRIST, &[(0.0, 15.0), (30.0, 12.0), (60.0, 15.0)]),
                (CH3_UP, &[(0.0, -28.0), (30.0, -25.0), (60.0, -28.0)]),
                (CH3_LOW, &[(0.0, 48.0), (30.0, 51.0), (60.0, 48.0)]),
                (CH3_ABD, &[(0.0, 16.0), (30.0, 20.0), (60.0, 16.0)]),
                (CH_ROOT_Z, &[(0.0, 0.0), (15.0, 0.8), (30.0, 0.0), (45.0, -0.8), (60.0, 0.0)]),
                (CH_CHEST_YAW, &[(0.0, 0.0), (15.0, 4.0), (30.0, 0.0), (45.0, -4.0), (60.0, 0.0)]),
                (CH_HEAD_YAW, &[(0.0, 0.0), (20.0, -3.0), (40.0, 3.0), (60.0, 0.0)]),
                (CH_SQUASH, &[(0.0, 1.0), (30.0, 1.012), (60.0, 1.0)]),
            ],
        ),
        // 1 四臂 · 乱斩（24 帧）：主剑臂与副剑臂错相位劈砍，副手臂张开保持平衡，另一只手反向甩
        clip_from_defs(
            &defs,
            "四臂 · 乱斩",
            false,
            24.0,
            &[(0.0, "起势"), (10.0, "命中"), (24.0, "收势")],
            &[
                (CH_ROOT_X, &[(0.0, 0.0), (6.0, 5.0), (10.0, 12.0), (24.0, 8.0)]),
                (CH_ROOT_Y, &[(0.0, 92.0), (6.0, 86.0), (10.0, 84.0), (24.0, 90.0)]),
                (CH_ROOT_Z, &[(0.0, 0.0), (6.0, 4.0), (10.0, 18.0), (24.0, 8.0)]),
                (CH_PELVIS, &[(0.0, 0.0), (6.0, 4.0), (10.0, 10.0), (24.0, 4.0)]),
                (CH_SPINE, &[(0.0, 0.0), (6.0, 10.0), (10.0, 24.0), (14.0, 16.0), (24.0, 6.0)]),
                (CH_HEAD, &[(0.0, 0.0), (10.0, -8.0), (24.0, 0.0)]),
                (CH_BODY_YAW, &[(0.0, 0.0), (4.0, -10.0), (10.0, 12.0), (16.0, 16.0), (24.0, 6.0)]),
                (CH_CHEST_YAW, &[(0.0, 0.0), (4.0, -18.0), (8.0, 6.0), (10.0, 22.0), (16.0, 12.0), (24.0, 0.0)]),
                (CH_HEAD_YAW, &[(0.0, 0.0), (10.0, -10.0), (24.0, 0.0)]),
                // 主剑臂：大横扫
                (CH_ARM1_UP, &[(0.0, 30.0), (4.0, -110.0), (8.0, 50.0), (10.0, 78.0), (14.0, 66.0), (24.0, 30.0)]),
                (CH_ARM1_LOW, &[(0.0, 55.0), (4.0, 35.0), (10.0, 12.0), (24.0, 50.0)]),
                (CH_WRIST, &[(0.0, 15.0), (4.0, 30.0), (8.0, -15.0), (10.0, -28.0), (24.0, 15.0)]),
                (CH_ARM1_ABD, &[(0.0, 12.0), (4.0, 48.0), (8.0, 40.0), (10.0, 30.0), (24.0, 14.0)]),
                // 空手臂：反向拉开
                (CH_ARM2_UP, &[(0.0, -20.0), (6.0, -45.0), (12.0, -10.0), (24.0, -20.0)]),
                (CH_ARM2_LOW, &[(0.0, 25.0), (6.0, 50.0), (12.0, 30.0), (24.0, 25.0)]),
                (CH_ARM2_ABD, &[(0.0, 12.0), (10.0, 34.0), (24.0, 12.0)]),
                // 副剑臂：同一拍里反手向上撩
                (CH2_UP, &[(0.0, 28.0), (4.0, -40.0), (8.0, 55.0), (10.0, 85.0), (14.0, 70.0), (24.0, 35.0)]),
                (CH2_LOW, &[(0.0, 52.0), (4.0, 30.0), (10.0, 15.0), (24.0, 48.0)]),
                (CH2_ABD, &[(0.0, 16.0), (4.0, 42.0), (10.0, 28.0), (24.0, 16.0)]),
                (CH2_WRIST, &[(0.0, 15.0), (4.0, 30.0), (8.0, -15.0), (10.0, -30.0), (24.0, 15.0)]),
                // 副手臂：另一侧张开甩动
                (CH3_UP, &[(0.0, -28.0), (4.0, -70.0), (8.0, 30.0), (10.0, 62.0), (14.0, 48.0), (24.0, -24.0)]),
                (CH3_LOW, &[(0.0, 48.0), (4.0, 30.0), (10.0, 16.0), (24.0, 44.0)]),
                (CH3_ABD, &[(0.0, 16.0), (4.0, 40.0), (10.0, 26.0), (24.0, 16.0)]),
                // 腿：弓步
                (CH_LEG1_UP, &[(0.0, 20.0), (6.0, 40.0), (10.0, 38.0), (24.0, 22.0)]),
                (CH_LEG1_LOW, &[(0.0, -15.0), (6.0, -48.0), (10.0, -42.0), (24.0, -16.0)]),
                (CH_LEG2_UP, &[(0.0, -25.0), (6.0, -42.0), (10.0, -36.0), (24.0, -24.0)]),
                (CH_LEG2_LOW, &[(0.0, 15.0), (6.0, 30.0), (10.0, 26.0), (24.0, 15.0)]),
                (CH_LEG1_ABD, &[(0.0, 4.0), (10.0, 12.0), (24.0, 6.0)]),
                (CH_LEG2_ABD, &[(0.0, 4.0), (10.0, 10.0), (24.0, 6.0)]),
                (CH_SQUASH, &[(0.0, 1.0), (8.0, 1.05), (12.0, 1.02), (24.0, 1.0)]),
                (CH_HIT, &[(0.0, 0.0), (9.0, 0.0), (10.0, 1.0), (11.0, 0.0), (24.0, 0.0)]),
                (CH_SLASH, &[(0.0, 0.0), (4.0, 0.2), (7.0, 1.0), (10.0, 1.0), (14.0, 0.4), (24.0, 0.0)]),
            ],
        ),
        // 2 四臂 · 受击（18 帧）：四条手臂一起往里缩 / 张开撑住
        clip_from_defs(
            &defs,
            "四臂 · 受击",
            false,
            18.0,
            &[(0.0, "待机"), (4.0, "受击"), (10.0, "后仰最深")],
            &[
                (CH_ROOT_X, &[(0.0, 0.0), (4.0, -7.0), (10.0, -10.0), (18.0, -4.0)]),
                (CH_ROOT_Y, &[(0.0, 92.0), (4.0, 88.0), (10.0, 90.0), (18.0, 92.0)]),
                (CH_ROOT_Z, &[(0.0, 0.0), (4.0, -8.0), (10.0, -12.0), (18.0, -4.0)]),
                (CH_PELVIS, &[(0.0, 0.0), (4.0, -14.0), (10.0, -8.0), (18.0, 0.0)]),
                (CH_SPINE, &[(0.0, 0.0), (4.0, -22.0), (12.0, -8.0), (18.0, 0.0)]),
                (CH_HEAD, &[(0.0, 0.0), (4.0, -16.0), (8.0, 6.0), (18.0, 0.0)]),
                (CH_CHEST_YAW, &[(0.0, 0.0), (4.0, 16.0), (10.0, 6.0), (18.0, 0.0)]),
                (CH_HEAD_YAW, &[(0.0, 0.0), (4.0, -14.0), (8.0, 6.0), (18.0, 0.0)]),
                (CH_ARM1_UP, &[(0.0, 30.0), (4.0, 58.0), (10.0, 40.0), (18.0, 30.0)]),
                (CH_ARM1_LOW, &[(0.0, 55.0), (4.0, 40.0), (10.0, 50.0), (18.0, 55.0)]),
                (CH_ARM1_ABD, &[(0.0, 12.0), (4.0, 34.0), (10.0, 22.0), (18.0, 12.0)]),
                (CH_ARM2_UP, &[(0.0, -20.0), (4.0, -58.0), (10.0, -36.0), (18.0, -20.0)]),
                (CH_ARM2_LOW, &[(0.0, 25.0), (4.0, 45.0), (10.0, 35.0), (18.0, 25.0)]),
                (CH_ARM2_ABD, &[(0.0, 12.0), (4.0, 34.0), (10.0, 22.0), (18.0, 12.0)]),
                (CH2_UP, &[(0.0, 28.0), (4.0, 55.0), (10.0, 38.0), (18.0, 28.0)]),
                (CH2_LOW, &[(0.0, 52.0), (4.0, 40.0), (10.0, 46.0), (18.0, 52.0)]),
                (CH2_ABD, &[(0.0, 16.0), (4.0, 38.0), (10.0, 26.0), (18.0, 16.0)]),
                (CH3_UP, &[(0.0, -28.0), (4.0, -60.0), (10.0, -38.0), (18.0, -28.0)]),
                (CH3_LOW, &[(0.0, 48.0), (4.0, 36.0), (10.0, 44.0), (18.0, 48.0)]),
                (CH3_ABD, &[(0.0, 16.0), (4.0, 38.0), (10.0, 26.0), (18.0, 16.0)]),
                (CH_LEG1_UP, &[(0.0, 20.0), (4.0, 10.0), (18.0, 20.0)]),
                (CH_LEG1_LOW, &[(0.0, -15.0), (4.0, -8.0), (18.0, -15.0)]),
                (CH_LEG2_UP, &[(0.0, -25.0), (4.0, -40.0), (18.0, -25.0)]),
                (CH_LEG2_LOW, &[(0.0, 15.0), (4.0, 28.0), (18.0, 15.0)]),
                (CH_SQUASH, &[(0.0, 1.0), (3.0, 0.96), (10.0, 1.0), (18.0, 1.0)]),
            ],
        ),
    ]
}

// ───────────────────────────── 示例动作：突击坦克 ─────────────────────────────

fn build_vehicle_clips() -> Vec<Clip> {
    use anim::*;
    let defs = VEH_DEFS.to_vec();
    vec![
        // 0 巡航（循环 60 帧）：四轮匀速自转（一圈 720°，首尾同余），悬挂起伏 + 车身轻微摇摆 + 炮塔小幅扫描
        clip_from_defs(
            &defs,
            "巡航",
            true,
            60.0,
            &[(0.0, "起步"), (30.0, "巡航中点")],
            &[
                (VEH_Y, &[(0.0, 62.0), (8.0, 62.7), (16.0, 61.6), (24.0, 62.8), (32.0, 61.8), (40.0, 62.7), (48.0, 61.7), (60.0, 62.0)]),
                (VEH_PITCH, &[(0.0, 0.0), (10.0, 1.4), (20.0, -0.8), (30.0, 1.2), (40.0, -0.6), (50.0, 1.0), (60.0, 0.0)]),
                (VEH_ROLL, &[(0.0, 0.0), (15.0, 1.6), (30.0, 0.0), (45.0, -1.4), (60.0, 0.0)]),
                (VEH_TURRET, &[(0.0, 0.0), (15.0, 4.0), (30.0, 0.0), (45.0, -4.0), (60.0, 0.0)]),
                (VEH_BARREL, &[(0.0, 18.0), (15.0, 16.5), (30.0, 19.5), (45.0, 17.0), (60.0, 18.0)]),
                (VEH_W_RF, &[(0.0, 0.0), (60.0, 720.0)]),
                (VEH_W_LF, &[(0.0, 0.0), (60.0, 720.0)]),
                (VEH_W_RR, &[(0.0, 0.0), (60.0, 720.0)]),
                (VEH_W_LR, &[(0.0, 0.0), (60.0, 720.0)]),
                (VEH_STEER, &[(0.0, 0.0), (20.0, 4.0), (40.0, -4.0), (60.0, 0.0)]),
            ],
        ),
        // 1 炮击（24 帧）：炮塔转向瞄准 → 开火（炮口火光 + 命中帧 + 炮管后坐 18cm + 车体后坐抬头）→ 回稳
        clip_from_defs(
            &defs,
            "炮击",
            false,
            24.0,
            &[(0.0, "待发"), (8.0, "开火"), (16.0, "回稳")],
            &[
                (VEH_Y, &[(0.0, 62.0), (7.0, 62.0), (9.0, 61.4), (12.0, 61.9), (24.0, 62.0)]),
                (VEH_Z, &[(0.0, 0.0), (7.0, 0.0), (9.0, -5.0), (12.0, -13.0), (18.0, -9.0), (24.0, 0.0)]),
                (VEH_PITCH, &[(0.0, 0.0), (7.0, 0.0), (9.0, -6.0), (13.0, -3.5), (18.0, -1.0), (24.0, 0.0)]),
                (VEH_ROLL, &[(0.0, 0.0), (9.0, 1.5), (14.0, -1.0), (24.0, 0.0)]),
                (VEH_TURRET, &[(0.0, 0.0), (3.0, 22.0), (8.0, 28.0), (14.0, 26.0), (24.0, 0.0)]),
                (VEH_BARREL, &[(0.0, 18.0), (4.0, 10.0), (7.0, 10.0), (8.0, 14.0), (10.0, 26.0), (13.0, 16.0), (18.0, 18.0), (24.0, 18.0)]),
                (VEH_RECOIL, &[(0.0, 0.0), (7.0, 0.0), (8.0, 2.0), (9.0, 18.0), (12.0, 6.0), (15.0, 0.0), (24.0, 0.0)]),
                (VEH_HIT, &[(0.0, 0.0), (8.0, 0.0), (9.0, 1.0), (10.0, 0.0), (24.0, 0.0)]),
                (VEH_FX, &[(0.0, 0.0), (6.0, 0.0), (7.0, 0.25), (8.0, 1.0), (9.0, 0.75), (11.0, 0.2), (12.0, 0.0), (24.0, 0.0)]),
            ],
        ),
        // 2 越障（循环 48 帧）：压过障碍——车体抬高、抬头爬坡 → 坡顶低头 → 落地回弹，四轮不等速打滑
        clip_from_defs(
            &defs,
            "越障",
            true,
            48.0,
            &[(0.0, "平路"), (12.0, "上坡"), (24.0, "坡顶"), (36.0, "下坡")],
            &[
                (VEH_Y, &[(0.0, 62.0), (6.0, 66.0), (12.0, 76.0), (18.0, 80.0), (24.0, 74.0), (30.0, 66.0), (36.0, 62.0), (42.0, 63.0), (48.0, 62.0)]),
                (VEH_PITCH, &[(0.0, 0.0), (6.0, -6.0), (12.0, -11.0), (18.0, -3.0), (24.0, 7.0), (30.0, 10.0), (36.0, 5.0), (42.0, -3.0), (48.0, 0.0)]),
                (VEH_ROLL, &[(0.0, 0.0), (6.0, 9.0), (12.0, 5.0), (18.0, -6.0), (24.0, -10.0), (30.0, -4.0), (36.0, 8.0), (42.0, 4.0), (48.0, 0.0)]),
                (VEH_TURRET, &[(0.0, 0.0), (12.0, -3.0), (24.0, 3.0), (36.0, 0.0), (48.0, 0.0)]),
                (VEH_BARREL, &[(0.0, 18.0), (12.0, 22.0), (24.0, 19.0), (36.0, 16.0), (48.0, 18.0)]),
                (VEH_W_RF, &[(0.0, 0.0), (12.0, 170.0), (24.0, 350.0), (36.0, 530.0), (48.0, 720.0)]),
                (VEH_W_LF, &[(0.0, 0.0), (12.0, 150.0), (24.0, 330.0), (36.0, 525.0), (48.0, 720.0)]),
                (VEH_W_RR, &[(0.0, 0.0), (12.0, 165.0), (24.0, 355.0), (36.0, 520.0), (48.0, 720.0)]),
                (VEH_W_LR, &[(0.0, 0.0), (12.0, 155.0), (24.0, 315.0), (36.0, 515.0), (48.0, 720.0)]),
                (VEH_STEER, &[(0.0, 0.0), (12.0, 6.0), (24.0, 0.0), (36.0, -6.0), (48.0, 0.0)]),
            ],
        ),
    ]
}

/// 各骨架的默认动作库（给 `AnimState::for_rig` 用）。人形走 `anim.rs` 里原来的 6 个内置动作。
pub fn build_clips(rig: RigId) -> Vec<Clip> {
    match rig {
        RigId::Humanoid => Vec::new(), // 不会走到：for_rig 对人形直接用 anim.rs 里原来的 6 个内置动作
        RigId::FourArm => build_four_arm_clips(),
        RigId::Vehicle => build_vehicle_clips(),
        RigId::Custom => Vec::new(), // 不会走到：自定义骨架的动作库存在 AnimState::custom 里
    }
}

pub fn default_seq(rig: RigId) -> Vec<usize> {
    match rig {
        RigId::Humanoid => vec![0, 2, 3, 4, 0],
        RigId::FourArm => vec![0, 1, 0],
        RigId::Vehicle => vec![0, 1, 0],
        RigId::Custom => vec![0],
    }
}

pub fn default_clip(rig: RigId) -> usize {
    match rig {
        RigId::Humanoid => 3,
        RigId::FourArm => 1,
        RigId::Vehicle => 1,
        RigId::Custom => 0,
    }
}

// 让 `AnimState::new()` 里默认通道常量可用（人形的 CH_ARM1_UP 等来自 anim）。
#[allow(dead_code)]
const _: () = ();

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig3d::{rig_from_pose, Rig};

    fn humanoid_pose(s: &anim::AnimState, clip: usize, f: f32) -> Vec<f32> {
        s.clips[clip].pose(f)
    }

    /// 通用骨架（数据版人形）必须和第九轮写死的 `rig3d::rig_from_pose` 逐关节一致。
    #[test]
    fn humanoid_skeleton_matches_rig3d() {
        let s = anim::AnimState::new();
        let skel = skeleton(RigId::Humanoid);
        let frames: &[(usize, f32)] = &[
            (anim::CLIP_IDLE, 0.0),
            (anim::CLIP_IDLE, 30.0),
            (anim::CLIP_WALK, 10.0),
            (anim::CLIP_WINDUP, 14.0),
            (anim::CLIP_SLASH, 0.0),
            (anim::CLIP_SLASH, 10.0),
            (anim::CLIP_SLASH, 16.5),
            (anim::CLIP_RECOVER, 8.4),
            (anim::CLIP_HIT, 10.0),
        ];
        for &(c, f) in frames {
            let pose = humanoid_pose(&s, c, f);
            let rig: Rig = rig_from_pose(&pose);
            let sp = eval(skel, &pose);
            let near = |a: V3, b: V3| a.sub(b).len() < 2e-3;
            assert!(near(sp.bones[0].joint, rig.pelvis), "pelvis clip {c} f{f}");
            assert!(near(sp.bones[0].tip, rig.waist), "waist clip {c} f{f}");
            assert!(near(sp.bones[1].tip, rig.chest), "chest clip {c} f{f}");
            assert!(near(sp.bones[2].tip, rig.neck), "neck clip {c} f{f}");
            assert!(near(sp.bones[3].joint, rig.head), "head clip {c} f{f}");
            assert!(near(sp.bones[4].joint, rig.sh[0]), "sh0 clip {c} f{f}");
            assert!(near(sp.bones[5].tip, rig.el[0]), "el0 clip {c} f{f}");
            assert!(near(sp.bones[6].tip, rig.wr[0]), "wr0 clip {c} f{f}");
            assert!(near(sp.bones[7].tip, rig.blade_tip), "blade tip clip {c} f{f}");
            assert!(near(sp.bones[8].joint, rig.sh[1]), "sh1 clip {c} f{f}");
            assert!(near(sp.bones[9].tip, rig.el[1]), "el1 clip {c} f{f}");
            assert!(near(sp.bones[10].tip, rig.wr[1]), "wr1 clip {c} f{f}");
            assert!(near(sp.bones[12].joint, rig.hip[0]), "hip0 clip {c} f{f}");
            assert!(near(sp.bones[13].tip, rig.knee[0]), "knee0 clip {c} f{f}");
            assert!(near(sp.bones[14].tip, rig.ankle[0]), "ankle0 clip {c} f{f}");
            assert!(near(sp.bones[15].tip, rig.toe[0]), "toe0 clip {c} f{f}");
            assert!(near(sp.bones[16].joint, rig.hip[1]), "hip1 clip {c} f{f}");
            assert!(near(sp.bones[17].tip, rig.knee[1]), "knee1 clip {c} f{f}");
            assert!(near(sp.bones[18].tip, rig.ankle[1]), "ankle1 clip {c} f{f}");
            assert!(near(sp.bones[19].tip, rig.toe[1]), "toe1 clip {c} f{f}");
            // 剑方向
            let bdir = sp.bones[7].tip.sub(sp.bones[7].joint).norm();
            // rig3d 的 blade_dir 会被整体挤压倍率缩放（不是单位向量），这里归一化后再比
            assert!(bdir.sub(rig.blade_dir.norm()).len() < 2e-3, "blade dir clip {c} f{f}");
        }
    }

    #[test]
    fn four_arm_has_four_arm_chains() {
        let st = anim::AnimState::for_rig(RigId::FourArm);
        let skel = skeleton(RigId::FourArm);
        assert_eq!(skel.bones.len(), 28);
        assert_eq!(st.clips[1].channels.len(), 32);
        assert_eq!(st.rig, RigId::FourArm);
        let pose = st.clips[1].pose(10.0); // 四臂乱斩命中帧
        let sp = eval(skel, &pose);
        // 四个腕 / 剑尖在 3D 里各在不同位置
        let tips = [
            sp.bones[7].tip,   // 主剑
            sp.bones[10].tip,  // 空手
            sp.bones[23].tip,  // 副剑
            sp.bones[26].tip,  // 副手
        ];
        for i in 0..4 {
            assert!(tips[i].y.is_finite() && tips[i].x.is_finite() && tips[i].z.is_finite());
            for j in i + 1..4 {
                assert!(tips[i].sub(tips[j]).len() > 15.0, "arm tips {i} / {j} overlap");
            }
        }
        // 副剑臂（ch25）只动右副臂，不影响主剑尖
        let mut p2 = st.clips[1].pose(0.0);
        let base = eval(skel, &p2);
        p2[CH2_UP] += 60.0;
        let moved = eval(skel, &p2);
        assert!(moved.bones[23].tip.sub(base.bones[23].tip).len() > 20.0);
        assert!(moved.bones[7].tip.sub(base.bones[7].tip).len() < 1e-3);
        // 副臂是铜色槽位（数据里标了 Accent）
        assert_eq!(skel.bones[21].tint, Tint::Accent);
        assert_eq!(skel.bones[25].tint, Tint::Accent);
        // 通道 ↔ 骨头反查
        assert_eq!(skel.bone_of_channel(CH2_UP), Some(21));
        assert!(skel.channels_of_bone(0).contains(&anim::CH_ROOT_Z));
        assert!(skel.channels_of_bone(5).contains(&CH2_UP) == false);
    }

    #[test]
    fn vehicle_wheels_touch_ground_and_hinges_work() {
        let st = anim::AnimState::for_rig(RigId::Vehicle);
        let skel = skeleton(RigId::Vehicle);
        assert_eq!(skel.bones.len(), 9);
        assert_eq!(st.clips[0].channels.len(), 16);
        let idle = st.clips[0].pose(0.0);
        let sp = eval(skel, &idle);

        // 默认姿态（F0）四个轮子中心离地 = 轮半径 26 → 轮子正好贴地
        for w in [1usize, 2, 3, 4] {
            let c = sp.bones[w].joint;
            assert!((c.y - 26.0).abs() < 1e-3, "wheel {w} center y = {}", c.y);
            assert!(c.x.abs() > 50.0 && c.z.abs() > 60.0);
        }
        // 车体盒子在轮子上方：车体中心高 62
        assert!((sp.bones[0].joint.y - 62.0).abs() < 1e-3);

        // 轮子自转：自转 90° 后轮盘平面里的 Y 轴方向变了（辐条会跟着转）
        let mut p = idle.clone();
        p[VEH_W_RF] = 90.0;
        let spun = eval(skel, &p);
        let u0 = mv(sp.bones[1].rot, UP);
        let u1 = mv(spun.bones[1].rot, UP);
        assert!(u0.sub(u1).len() > 1.0, "wheel spin should rotate the rim basis");
        assert!(spun.bones[1].joint.sub(sp.bones[1].joint).len() < 1e-4, "spin is rotation only");
        // 自转不影响姿势差（转一圈和转半圈不算姿势不一致）
        assert_eq!(anim::ch_weight(Kind::Spin), 0.0);

        // 前轮转向：前轮轴绕 Y 转，后轮不跟
        let mut p = idle.clone();
        p[VEH_STEER] = 25.0;
        let st2 = eval(skel, &p);
        let ax0 = mv(sp.bones[1].rot, v3(1.0, 0.0, 0.0));
        let ax1 = mv(st2.bones[1].rot, v3(1.0, 0.0, 0.0));
        assert!(ax0.sub(ax1).len() > 0.3, "front wheel should steer");
        let rx0 = mv(sp.bones[3].rot, v3(1.0, 0.0, 0.0));
        let rx1 = mv(st2.bones[3].rot, v3(1.0, 0.0, 0.0));
        assert!(rx0.sub(rx1).len() < 1e-4, "rear wheel must not steer");

        // 炮塔转向：炮口横移；炮管俯仰：炮口抬高
        let m0 = sp.tip_point(skel).unwrap();
        let mut p = idle.clone();
        p[VEH_TURRET] = 40.0;
        let m1 = eval(skel, &p).tip_point(skel).unwrap();
        assert!((m1.x - m0.x).abs() > 50.0, "turret yaw swings muzzle sideways");
        let mut p = idle.clone();
        p[VEH_BARREL] = 45.0;
        let m2 = eval(skel, &p).tip_point(skel).unwrap();
        assert!(m2.y > m0.y + 30.0, "raising barrel pitch lifts the muzzle");

        // 炮管后坐：炮口沿炮管轴往后缩 18cm，高度基本不变
        let mut p = idle.clone();
        p[VEH_RECOIL] = 18.0;
        let m3 = eval(skel, &p).tip_point(skel).unwrap();
        let d = m0.sub(m3);
        assert!((d.len() - 18.0).abs() < 0.05, "recoil slide = 18cm, got {}", d.len());
        assert!(d.z > 15.0 && d.y.abs() < 8.0, "recoil goes back along the bore");

        // 炮击动作的命中帧有命中 / 火光通道，且特效挂点 = 炮口
        let fire = st.clips[1].pose(9.0);
        assert!(fire[VEH_HIT] > 0.5 && st.clips[1].pose(8.0)[VEH_FX] > 0.9);
        assert_eq!(skel.tip_bone, Some(7));
        assert!(!skel.fx_ribbon);
    }

    #[test]
    fn all_rigs_build_clips_with_matching_channel_counts() {
        for rig in RigId::ALL {
            let sk = skeleton(rig);
            assert_eq!(sk.defs.len(), sk.channels_of_bone_all(), "rig {rig:?}");
            if rig == RigId::Humanoid {
                continue;
            }
            let clips = build_clips(rig);
            assert!(clips.len() >= 3);
            for c in &clips {
                assert_eq!(c.channels.len(), sk.defs.len());
                assert!(c.base_len > 0.0);
                for (i, ch) in c.channels.iter().enumerate() {
                    assert_eq!(ch.name, sk.defs[i].0);
                    assert_eq!(ch.kind, sk.defs[i].1);
                }
                // 每个动作每一帧都能求值、不出 NaN
                for f in [0.0, c.base_len * 0.5, c.base_len] {
                    let sp = eval(sk, &c.pose(f));
                    assert_eq!(sp.bones.len(), sk.bones.len());
                    for bp in &sp.bones {
                        assert!(bp.joint.x.is_finite() && bp.joint.y.is_finite() && bp.joint.z.is_finite());
                        assert!(bp.tip.x.is_finite() && bp.tip.y.is_finite() && bp.tip.z.is_finite());
                    }
                }
            }
        }
    }

    #[test]
    fn builtin_fx_tables_match_old_hardcoded_effects() {
        let h = skeleton(RigId::Humanoid);
        assert_eq!(h.fx.len(), 1);
        assert_eq!(h.fx[0].kind, FxKind::SlashRibbon);
        assert_eq!(h.fx[0].bone, h.tip_bone.unwrap());
        assert_eq!(Some(h.fx[0].ch), h.fx_ch);
        assert!(h.fx[0].at_tip);
        let f = skeleton(RigId::FourArm);
        assert_eq!(f.fx[0].kind, FxKind::SlashRibbon);
        assert_eq!(f.fx[0].bone, f.tip_bone.unwrap());
        let v = skeleton(RigId::Vehicle);
        assert_eq!(v.fx.len(), 1);
        assert_eq!(v.fx[0].kind, FxKind::MuzzleFlash);
        assert_eq!(v.fx[0].bone, v.tip_bone.unwrap());
        assert_eq!(Some(v.fx[0].ch), v.fx_ch);
        assert!(!v.fx_ribbon);
    }

    #[test]
    fn custom_bone_add_then_remove_reindexes_everything() {
        let mut sk = skeleton(RigId::Humanoid).clone();
        let (nb0, nd0) = (sk.bones.len(), sk.defs.len());
        let (bi, ch) = sk.push_child_bone(7).expect("加子骨");
        assert_eq!((bi, ch), (nb0, nd0));
        assert_eq!(sk.bones[bi].parent, Some(7));
        assert_eq!(sk.bones[bi].anchor, Anchor::Tip);
        assert_eq!(sk.channels_of_bone(bi), vec![ch]);
        assert_eq!(sk.defs.len(), nd0 + 1);
        // 新加的骨默认挂在剑尖正下方 16cm、有一根摆角通道
        let sp = eval(&sk, &vec![0.0; sk.defs.len()]);
        assert!((sp.bones[bi].joint.x - sp.bones[7].tip.x).abs() < 1e-4);
        assert!((sp.bones[bi].joint.y - sp.bones[7].tip.y).abs() < 1e-4);
        // 根骨不能删
        assert!(sk.remove_bone(0).is_none());
        // 删掉 7 号（剑）：它独占的通道被删、挂在它身上的刀光带 fx 一起没、tip_bone 回落到父骨、后面的骨/通道下标整体前移
        let mine = sk.channels_of_bone(7);
        assert!(!mine.is_empty());
        let parent7 = sk.bones[7].parent.unwrap();
        let removed = sk.remove_bone(7).expect("删剑");
        assert_eq!(removed, mine);
        assert_eq!(sk.bones.len(), nb0); // 加了 1 又删了 1
        assert_eq!(sk.defs.len(), nd0 + 1 - removed.len());
        assert!(sk.fx.is_empty(), "挂在被删骨上的 fx 应一起删掉");
        assert_eq!(sk.tip_bone, Some(parent7));
        // 新加的骨（原下标 nb0，在 7 号后面 → 前移 1）父骨改成 7 号的父骨
        assert_eq!(sk.bones[bi - 1].parent, Some(parent7));
        assert_eq!(sk.channels_of_bone(bi - 1), vec![ch - removed.len()]);
        // 所有引用都不越界
        let _ = sk.channels_of_bone_all();
        for b in 0..sk.bones.len() {
            if let Some(p) = sk.bones[b].parent {
                assert!(p < b, "父骨必须排在子骨前面（拓扑序）");
            }
        }
        // 删完还能正常求值
        let sp = crate::skeleton::eval(&sk, &vec![0.0; sk.defs.len()]);
        assert_eq!(sp.bones.len(), sk.bones.len());
    }

    impl Skeleton {
        /// 测试辅助：所有骨头引用的通道都必须在 defs 范围里。
        fn channels_of_bone_all(&self) -> usize {
            for b in 0..self.bones.len() {
                for c in self.channels_of_bone(b) {
                    assert!(c < self.defs.len(), "bone {b} references channel {c} out of {}", self.defs.len());
                }
            }
            self.defs.len()
        }
    }
}