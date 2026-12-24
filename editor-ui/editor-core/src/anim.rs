//! 动画 / 剪辑 的数据模型与操作。
//!
//! 这一层是把 ALT 时间轴插件（AnimLayerTracker）里真正值钱的东西翻成 Rust：
//!   · 关键帧自动分排：每个通道带 Kind（位移 / 旋转 / 缩放 / 事件 / 特效），界面按类分组上色
//!   · 总览标记行：所有关键帧位置自动汇总
//!   · 一键卡帧：把亚帧关键帧（9.6 帧这类）吸回整帧
//!   · 无损变速：变速不碰关键帧的姿势值，只叠加时间重映射 Warp，可多段、可逐段撤掉
//!   · 剪辑：入点 / 出点、裁剪——裁剪时在剪口补关键帧，保证剪口那一帧的姿势和剪之前一模一样
//!   · 动作一致性：循环接缝、片段衔接、剪口姿势、变速守恒、子帧体检，全部可检查、可一键修

pub const FPS: f32 = 30.0;
pub const CH_COUNT: usize = 25;

/// 第十一轮：把运行时生成的字符串（自定义骨名 / 通道名 / 动作名）转成 `&'static str`。
/// 骨架 / 动作的字段沿用第十轮的 `&'static str` 省克隆，自定义内容只在「新建 / 改名 / 导入 / 读档」时
/// 各泄露一次（原型阶段：一次会话几十次编辑 = 几 KB，可接受；正式版应把字段换成 `String` 或 `Arc<str>`）。
pub fn intern(s: impl Into<String>) -> &'static str {
    Box::leak(s.into().into_boxed_str())
}
/// 时间轴缩放范围：1.0 = 全片铺满；16× 时 20 帧的动作一屏只看见 1.25 帧
pub const TL_ZOOM_MIN: f32 = 1.0;
pub const TL_ZOOM_MAX: f32 = 16.0;

// ── 通道下标（画人偶时按这些下标取姿势）────────────────────────
pub const CH_ROOT_X: usize = 0;
pub const CH_ROOT_Y: usize = 1;
pub const CH_PELVIS: usize = 2;
pub const CH_SPINE: usize = 3;
pub const CH_HEAD: usize = 4;
pub const CH_ARM1_UP: usize = 5; // 持剑臂 · 上段
pub const CH_ARM1_LOW: usize = 6; // 持剑臂 · 下段（相对上段）
pub const CH_WRIST: usize = 7; // 武器挥角（相对前臂）
pub const CH_ARM2_UP: usize = 8; // 空手臂 · 上段
pub const CH_ARM2_LOW: usize = 9;
pub const CH_LEG1_UP: usize = 10; // 前腿 · 大腿（绝对角）
pub const CH_LEG1_LOW: usize = 11; // 前腿 · 小腿（绝对角）
pub const CH_LEG2_UP: usize = 12;
pub const CH_LEG2_LOW: usize = 13;
pub const CH_SQUASH: usize = 14; // 整体挤压（Scale）
pub const CH_HIT: usize = 15; // 事件 · 命中帧
pub const CH_SLASH: usize = 16; // 特效 · 刀光
// ── 第九轮：真正的 3D 自由度（旧 17 个通道保持原下标、原语义，新通道追加在后面）──
pub const CH_ROOT_Z: usize = 17; // 根位移 Z：纵深（+ 朝角色面向的方向迈）
pub const CH_BODY_YAW: usize = 18; // 身体转向 Yaw（绕 Y 轴，+ 向 +X 转）
pub const CH_CHEST_YAW: usize = 19; // 躯干扭转 Yaw（肩相对骨盆拧腰，+ 向 +X）
pub const CH_HEAD_YAW: usize = 20; // 头部转向 Yaw（相对胸段）
pub const CH_ARM1_ABD: usize = 21; // 持剑臂 · 外展（+ 向身体外侧张开）
pub const CH_ARM2_ABD: usize = 22; // 空手臂 · 外展
pub const CH_LEG1_ABD: usize = 23; // 前腿 · 外展（+ 向外）
pub const CH_LEG2_ABD: usize = 24; // 后腿 · 外展（+ 向外）

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Pos,
    Rot,
    /// 第十轮：无界自转（车轮这类转圈通道）——线性插值、不夹角度、不计入姿势差 Δ（转几圈和转 0 圈同一姿势）
    Spin,
    Scale,
    Event,
    Fx,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Pos => "位移",
            Kind::Rot => "旋转",
            Kind::Spin => "自转",
            Kind::Scale => "缩放",
            Kind::Event => "事件",
            Kind::Fx => "特效",
        }
    }
    /// 分排显示的分组顺序：位移 → 旋转 → 自转 → 缩放 → 特效 → 事件
    pub const ORDER: [Kind; 6] = [Kind::Pos, Kind::Rot, Kind::Spin, Kind::Scale, Kind::Fx, Kind::Event];
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Interp {
    Step,
    Linear,
    Smooth,
}

impl Interp {
    pub const ALL: [Interp; 3] = [Interp::Step, Interp::Linear, Interp::Smooth];
    pub fn label(self) -> &'static str {
        match self {
            Interp::Step => "阶梯 Step",
            Interp::Linear => "线性 Linear",
            Interp::Smooth => "平滑 Smooth",
        }
    }
}

/// 缓动手柄的默认值 (1/3, 0)：三次贝塞尔 P1=(1/3,0) P2=(2/3,1)，等价于经典 smoothstep。
pub const HANDLE_DEFAULT: [f32; 2] = [1.0 / 3.0, 0.0];

#[derive(Clone)]
pub struct Key {
    pub frame: f32,
    pub value: f32,
    pub interp: Interp,
    pub selected: bool,
    /// 自定义缓动手柄（只有 `Interp::Smooth` 生效）：
    /// 帧分量按两键的 Δ帧 取比例，值分量是**值空间绝对偏移**（不再除以 Δ值）：
    /// `out_h` = 出手柄，从本键指向下一键，P1 = (本键帧 + out_h.0 × Δ帧, 本键值 + out_h.1)；
    /// `in_h` = 入手柄，从本键向上一键回指，P2 = (下一键帧 − in_h.0 × Δ帧, 下一键值 − in_h.1)。
    /// 默认 (1/3, 0) 时 P1/P2 的 y 恰等于两键值 → 和经典 smoothstep 数学等价；
    /// 因为不再除以 Δ值，相邻两键值相等（dv = 0，一条水平线）时竖直拖手柄也能拉出弧。
    pub out_h: [f32; 2],
    pub in_h: [f32; 2],
}

impl Key {
    pub fn new(frame: f32, value: f32, interp: Interp) -> Self {
        Self {
            frame,
            value,
            interp,
            selected: false,
            out_h: HANDLE_DEFAULT,
            in_h: HANDLE_DEFAULT,
        }
    }

    /// 是否改过默认手柄（只要有一个分量偏离默认值就算）。
    pub fn has_custom_handles(&self) -> bool {
        (self.out_h[0] - HANDLE_DEFAULT[0]).abs() > 1e-3
            || (self.out_h[1] - HANDLE_DEFAULT[1]).abs() > 1e-3
            || (self.in_h[0] - HANDLE_DEFAULT[0]).abs() > 1e-3
            || (self.in_h[1] - HANDLE_DEFAULT[1]).abs() > 1e-3
    }

    pub fn reset_handles(&mut self) {
        self.out_h = HANDLE_DEFAULT;
        self.in_h = HANDLE_DEFAULT;
    }
}

#[derive(Clone)]
pub struct Channel {
    pub name: &'static str,
    pub kind: Kind,
    pub default: f32,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub keys: Vec<Key>,
}

/// 时间重映射的一段：源帧区间 [from, to] 内的节奏乘以 factor（>1 变快，<1 变慢）。
/// 只加在时间轴上，不改任何关键帧的姿势值 → 无损。
#[derive(Clone, Copy)]
pub struct Warp {
    pub from: f32,
    pub to: f32,
    pub factor: f32,
}

#[derive(Clone)]
pub struct Clip {
    pub name: &'static str,
    pub looped: bool,
    pub base_len: f32,
    pub channels: Vec<Channel>,
    pub warps: Vec<Warp>,
    /// 关键姿势标签（源帧, 名字）：起势 / 蓄力 / 命中 / 收招……
    pub pose_tags: Vec<(f32, &'static str)>,
}

/// 源帧 → 输出帧。
pub fn map_frame(f: f32, ops: &[Warp]) -> f32 {
    let mut x = f;
    for w in ops {
        if f > w.from {
            let d = f.min(w.to) - w.from;
            x += d * (w.factor - 1.0);
        }
    }
    x
}

/// 输出帧 → 源帧（map_frame 单调递增，二分反解）。
pub fn inv_map(y: f32, ops: &[Warp], base_len: f32) -> f32 {
    let y = y.clamp(0.0, map_frame(base_len, ops).max(0.001));
    if ops.is_empty() {
        return y.clamp(0.0, base_len);
    }
    let (mut lo, mut hi) = (0.0f32, base_len.max(0.001));
    for _ in 0..36 {
        let mid = (lo + hi) * 0.5;
        if map_frame(mid, ops) < y {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) * 0.5
}

pub fn sample_keys(keys: &[Key], f: f32, default: f32) -> f32 {
    if keys.is_empty() {
        return default;
    }
    if f <= keys[0].frame {
        return keys[0].value;
    }
    let n = keys.len();
    if f >= keys[n - 1].frame {
        return keys[n - 1].value;
    }
    for i in 0..n - 1 {
        let a = &keys[i];
        let b = &keys[i + 1];
        if f >= a.frame && f < b.frame {
            let span = b.frame - a.frame;
            if span <= 1e-6 {
                return b.value;
            }
            let t = (f - a.frame) / span;
            return match a.interp {
                Interp::Step => a.value,
                Interp::Linear => a.value + (b.value - a.value) * t,
                Interp::Smooth => {
                    if a.out_h == HANDLE_DEFAULT && b.in_h == HANDLE_DEFAULT {
                        // 默认手柄 = 经典 smoothstep（快路径，数值与旧版逐位一致）
                        let s = t * t * (3.0 - 2.0 * t);
                        a.value + (b.value - a.value) * s
                    } else {
                        // 值空间三次贝塞尔：x 决定参数 s，y 直接按「键值 + 手柄偏移」插值。
                        // 与旧的归一化写法对 dv≠0 数学等价，对 dv=0 也能弯（不再除以 0）。
                        let s = bezier_solve_s(t, a.out_h[0].clamp(0.0, 1.0), 1.0 - b.in_h[0].clamp(0.0, 1.0));
                        let u = 1.0 - s;
                        let (av, bv) = (a.value, b.value);
                        let c1 = av + a.out_h[1];
                        let c2 = bv - b.in_h[1];
                        u * u * u * av + 3.0 * u * u * s * c1 + 3.0 * u * s * s * c2 + s * s * s * bv
                    }
                }
            };
        }
    }
    keys[n - 1].value
}

/// 三次贝塞尔的 x 反解：控制点 x 为 `x1`、`x2`（都在 [0,1] 内，x(s) 单调），给定 x=t 解出参数 s∈[0,1]。
/// 牛顿迭代为主，不收敛再二分兜底。
pub fn bezier_solve_s(t: f32, x1: f32, x2: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let x_at = |s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * x1 + 3.0 * u * s * s * x2 + s * s * s
    };
    let dx_at = |s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * x1 + 6.0 * u * s * (x2 - x1) + 3.0 * s * s * (1.0 - x2)
    };
    let mut s = t;
    let mut ok = false;
    for _ in 0..8 {
        let err = x_at(s) - t;
        if err.abs() < 1e-5 {
            ok = true;
            break;
        }
        let d = dx_at(s);
        if d.abs() < 1e-4 {
            break;
        }
        s = (s - err / d).clamp(0.0, 1.0);
    }
    if !ok && (x_at(s) - t).abs() > 1e-4 {
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..24 {
            let m = 0.5 * (lo + hi);
            if x_at(m) < t {
                lo = m;
            } else {
                hi = m;
            }
        }
        s = 0.5 * (lo + hi);
    }
    s
}

/// 姿势差归一化权重：让不同量纲的通道能放进同一个 Δ 里。
pub fn ch_weight(kind: Kind) -> f32 {
    match kind {
        Kind::Pos => 0.5,        // 2 cm ≈ 1
        Kind::Rot => 1.0 / 30.0, // 30° ≈ 1
        Kind::Scale => 30.0,     // 3.3% ≈ 1
        // 事件 / 特效是「效果开关」，不属于身体姿势：
        // 衔接处刀光残量不一样不代表动作跳了，所以不参与姿势差 Δ 计算。
        Kind::Event => 0.0,
        Kind::Fx => 0.0,
        // 自转（车轮转几圈）视觉上等价于同余角度：首尾 0° vs 720° 仍是同一姿势，不算跳帧。
        Kind::Spin => 0.0,
    }
}

/// 一致性阈值：Δ ≤ 0.25 视为一致（约 7.5° / 0.5 cm）。
pub const POSE_OK: f32 = 0.25;

impl Clip {
    pub fn len_out(&self) -> f32 {
        map_frame(self.base_len, &self.warps)
    }

    /// 在输出帧 out_frame 采样某通道（自动经 Warp 反解回源帧）。
    pub fn sample(&self, ch: usize, out_frame: f32) -> f32 {
        let src = inv_map(out_frame, &self.warps, self.base_len);
        self.sample_src(ch, src)
    }

    pub fn sample_src(&self, ch: usize, src_frame: f32) -> f32 {
        let c = &self.channels[ch];
        sample_keys(&c.keys, src_frame, c.default)
    }

    /// 在输出帧 out_frame 把**所有通道**采样成一条姿势（长度 = 该骨架的通道数，人形 25 / 四臂 32 / 载具 16）。
    pub fn pose(&self, out_frame: f32) -> Vec<f32> {
        let n = self.channels.len();
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push(self.sample(i, out_frame));
        }
        out
    }

    /// 关键帧在「输出时间轴」上的位置（被 Warp 作用之后）。
    pub fn key_out_frame(&self, ch: usize, ki: usize) -> f32 {
        map_frame(self.channels[ch].keys[ki].frame, &self.warps)
    }

    pub fn total_keys(&self) -> usize {
        self.channels.iter().map(|c| c.keys.len()).sum()
    }

    /// 时间轴「缩略图带」要画哪些帧（输出时间轴）：姿势标签帧 ∪ 身体通道（位移/旋转/缩放）有键的帧，
    /// 相邻太近（< 1.6 帧）的合并，最多 16 张；带标签的帧优先保留。返回 (输出帧, 姿势标签)。
    pub fn thumb_frames(&self) -> Vec<(f32, Option<&'static str>)> {
        let tags: Vec<(f32, &'static str)> = self
            .pose_tags
            .iter()
            .map(|(f, n)| (map_frame(*f, &self.warps).clamp(0.0, self.len_out()), *n))
            .collect();
        let mut cands: Vec<f32> = Vec::new();
        for ch in 0..self.channels.len() {
            let c = &self.channels[ch];
            if matches!(c.kind, Kind::Event | Kind::Fx) {
                continue; // 命中帧 / 刀光不算姿势：由 pose_tags 管
            }
            for ki in 0..c.keys.len() {
                cands.push(self.key_out_frame(ch, ki));
            }
        }
        for (f, _) in &tags {
            cands.push(*f);
        }
        // 贴着姿势标签（±0.6 帧）的键帧直接并到标签帧上：一格只画一张，不叠罗汉
        for f in cands.iter_mut() {
            if let Some((tf, _)) = tags.iter().find(|(tf, _)| (tf - *f).abs() < 0.6) {
                *f = *tf;
            }
        }
        cands.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        cands.dedup_by(|a, b| (*a - *b).abs() < 0.05);
        let tag_of = |f: f32| -> Option<&'static str> {
            tags.iter()
                .find(|(tf, _)| (tf - f).abs() < 0.6)
                .map(|(_, n)| *n)
        };
        let mut out: Vec<(f32, Option<&'static str>)> = Vec::new();
        let mut last = f32::NEG_INFINITY;
        for f in cands {
            let tag = tag_of(f);
            if tag.is_some() || f - last >= 1.6 {
                out.push((f, tag));
                last = f;
            }
        }
        if out.len() > 16 {
            let step = (out.len() as f32 / 12.0).ceil() as usize;
            let n = out.len();
            out = out
                .into_iter()
                .enumerate()
                .filter(|(i, (_, tag))| tag.is_some() || i % step == 0 || *i == n - 1)
                .map(|(_, v)| v)
                .collect();
        }
        out
    }

    pub fn selected_count(&self) -> usize {
        self.channels
            .iter()
            .map(|c| c.keys.iter().filter(|k| k.selected).count())
            .sum()
    }

    /// 亚帧关键帧（不在整帧上的，比如 9.6 帧）。
    pub fn subframe_count(&self) -> usize {
        self.channels
            .iter()
            .flat_map(|c| c.keys.iter())
            .filter(|k| (k.frame - k.frame.round()).abs() > 1e-3)
            .count()
    }

    pub fn selected_key(&self) -> Option<(usize, usize)> {
        let mut found = None;
        for (ci, c) in self.channels.iter().enumerate() {
            for (ki, k) in c.keys.iter().enumerate() {
                if k.selected {
                    if found.is_some() {
                        return None; // 多于一个
                    }
                    found = Some((ci, ki));
                }
            }
        }
        found
    }

    pub fn clear_selection(&mut self) {
        for c in &mut self.channels {
            for k in &mut c.keys {
                k.selected = false;
            }
        }
    }

    pub fn sort_all(&mut self) {
        for c in &mut self.channels {
            c.keys
                .sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap_or(std::cmp::Ordering::Equal));
        }
    }
}

// ── 动作库数据 ─────────────────────────────────────────────────

/// 通道定义元组：`(名字, 类型, 默认值, 单位, 下限, 上限)`。
/// 第十轮起通道不再写死 25 个：每副骨架（人形 / 四臂 / 载具）各有一份定义表，动作的通道按定义表生成。
pub type ChannelDef = (&'static str, Kind, f32, &'static str, f32, f32);

const DEFS: [ChannelDef; CH_COUNT] = [
    ("根位移 X", Kind::Pos, 0.0, "cm", -80.0, 80.0),
    ("根高度 Y", Kind::Pos, 92.0, "cm", 40.0, 140.0),
    ("骨盆旋转", Kind::Rot, 0.0, "°", -90.0, 90.0),
    ("脊柱旋转", Kind::Rot, 0.0, "°", -90.0, 90.0),
    ("头部旋转", Kind::Rot, 0.0, "°", -60.0, 60.0),
    ("持剑臂 · 上段", Kind::Rot, 30.0, "°", -200.0, 200.0),
    ("持剑臂 · 下段", Kind::Rot, 55.0, "°", -140.0, 140.0),
    ("武器挥角", Kind::Rot, 15.0, "°", -180.0, 180.0),
    ("空手臂 · 上段", Kind::Rot, -20.0, "°", -200.0, 200.0),
    ("空手臂 · 下段", Kind::Rot, 25.0, "°", -140.0, 140.0),
    ("前腿 · 大腿", Kind::Rot, 20.0, "°", -140.0, 140.0),
    ("前腿 · 小腿", Kind::Rot, -15.0, "°", -140.0, 140.0),
    ("后腿 · 大腿", Kind::Rot, -25.0, "°", -140.0, 140.0),
    ("后腿 · 小腿", Kind::Rot, 15.0, "°", -140.0, 140.0),
    ("整体挤压", Kind::Scale, 1.0, "×", 0.6, 1.6),
    ("事件 · 命中帧", Kind::Event, 0.0, "", 0.0, 1.0),
    ("特效 · 刀光", Kind::Fx, 0.0, "", 0.0, 1.0),
    // ── 3D 自由度（追加在后，旧档没有这些通道的键 → 读进来就是默认值）──
    ("根位移 Z（纵深）", Kind::Pos, 0.0, "cm", -120.0, 120.0),
    ("身体转向 Yaw", Kind::Rot, 0.0, "°", -180.0, 180.0),
    ("躯干扭转 Yaw", Kind::Rot, 0.0, "°", -90.0, 90.0),
    ("头部转向 Yaw", Kind::Rot, 0.0, "°", -80.0, 80.0),
    ("持剑臂 · 外展", Kind::Rot, 10.0, "°", -160.0, 160.0),
    ("空手臂 · 外展", Kind::Rot, 10.0, "°", -160.0, 160.0),
    ("前腿 · 外展", Kind::Rot, 4.0, "°", -80.0, 80.0),
    ("后腿 · 外展", Kind::Rot, 4.0, "°", -80.0, 80.0),
];

/// 人形 25 通道定义表（第九轮的 25 个通道原样保留；`editor-core::skeleton` 里人形骨架用它）。
pub fn humanoid_defs() -> &'static [ChannelDef] {
    &DEFS
}

/// 按通道定义表 + 关键帧搭一个动作：`keys = &[(通道下标, &[(帧, 值)])]`。
/// 没给键的通道保留空键列表（采样时回落到默认值）。事件通道用阶梯插值，自转通道用线性插值（匀速转圈），其余平滑。
pub fn clip_from_defs(
    defs: &[ChannelDef],
    name: &'static str,
    looped: bool,
    base_len: f32,
    tags: &[(f32, &'static str)],
    keys: &[(usize, &[(f32, f32)])],
) -> Clip {
    let mut channels: Vec<Channel> = defs
        .iter()
        .map(|(n, k, d, u, lo, hi)| Channel {
            name: n,
            kind: *k,
            default: *d,
            unit: u,
            min: *lo,
            max: *hi,
            keys: Vec::new(),
        })
        .collect();
    for (ch, ks) in keys {
        let kind = channels[*ch].kind;
        let interp = match kind {
            Kind::Event => Interp::Step,
            Kind::Spin => Interp::Linear,
            _ => Interp::Smooth,
        };
        for (f, v) in ks.iter() {
            channels[*ch].keys.push(Key::new(*f, *v, interp));
        }
        channels[*ch]
            .keys
            .sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap_or(std::cmp::Ordering::Equal));
    }
    Clip {
        name,
        looped,
        base_len,
        channels,
        warps: Vec::new(),
        pose_tags: tags.to_vec(),
    }
}

pub const CLIP_IDLE: usize = 0;
pub const CLIP_WALK: usize = 1;
pub const CLIP_WINDUP: usize = 2;
pub const CLIP_SLASH: usize = 3;
pub const CLIP_RECOVER: usize = 4;
pub const CLIP_HIT: usize = 5;

fn build_humanoid_clips() -> Vec<Clip> {
    vec![
        // 0 待机：呼吸循环
        clip_from_defs(
            &DEFS,
            "待机",
            true,
            60.0,
            &[(0.0, "循环起点"), (30.0, "呼吸中点")],
            &[
                (CH_ROOT_Y, &[(0.0, 92.0), (15.0, 91.2), (30.0, 92.6), (45.0, 91.2), (60.0, 92.0)]),
                (CH_SPINE, &[(0.0, 0.0), (15.0, 2.5), (30.0, 0.0), (45.0, -2.5), (60.0, 0.0)]),
                (CH_HEAD, &[(0.0, 0.0), (20.0, 2.0), (40.0, -2.0), (60.0, 0.0)]),
                (CH_ARM1_UP, &[(0.0, 30.0), (30.0, 27.0), (60.0, 30.0)]),
                (CH_ARM1_LOW, &[(0.0, 55.0), (30.0, 58.0), (60.0, 55.0)]),
                (CH_ROOT_Z, &[(0.0, 0.0), (15.0, 0.8), (30.0, 0.0), (45.0, -0.8), (60.0, 0.0)]),
                (CH_BODY_YAW, &[(0.0, 0.0), (15.0, 2.0), (45.0, -2.0), (60.0, 0.0)]),
                (CH_CHEST_YAW, &[(0.0, 0.0), (15.0, 4.0), (30.0, 0.0), (45.0, -4.0), (60.0, 0.0)]),
                (CH_HEAD_YAW, &[(0.0, 0.0), (20.0, -3.0), (40.0, 3.0), (60.0, 0.0)]),
                (CH_SQUASH, &[(0.0, 1.0), (30.0, 1.012), (60.0, 1.0)]),
            ],
        ),
        // 1 行走：原地循环，左右脚交替
        clip_from_defs(
            &DEFS,
            "行走",
            true,
            40.0,
            &[(0.0, "左步"), (20.0, "右步")],
            &[
                (CH_ROOT_Y, &[(0.0, 90.0), (5.0, 92.2), (10.0, 90.2), (15.0, 92.2), (20.0, 90.0), (25.0, 92.2), (30.0, 90.2), (35.0, 92.2), (40.0, 90.0)]),
                (CH_ROOT_X, &[(0.0, 0.0), (10.0, 2.0), (20.0, 0.0), (30.0, -2.0), (40.0, 0.0)]),
                (CH_SPINE, &[(0.0, 2.0), (20.0, -2.0), (40.0, 2.0)]),
                (CH_ARM1_UP, &[(0.0, 36.0), (20.0, 18.0), (40.0, 36.0)]),
                (CH_ARM2_UP, &[(0.0, -28.0), (20.0, 22.0), (40.0, -28.0)]),
                (CH_LEG1_UP, &[(0.0, 32.0), (20.0, -24.0), (40.0, 32.0)]),
                (CH_LEG1_LOW, &[(0.0, -28.0), (10.0, 2.0), (20.0, 22.0), (30.0, 8.0), (40.0, -28.0)]),
                (CH_LEG2_UP, &[(0.0, -24.0), (20.0, 32.0), (40.0, -24.0)]),
                (CH_LEG2_LOW, &[(0.0, 22.0), (10.0, 8.0), (20.0, -28.0), (30.0, 2.0), (40.0, 22.0)]),
                (CH_CHEST_YAW, &[(0.0, 10.0), (20.0, -10.0), (40.0, 10.0)]),
                (CH_HEAD_YAW, &[(0.0, -4.0), (20.0, 4.0), (40.0, -4.0)]),
                (CH_ARM1_ABD, &[(0.0, 14.0), (20.0, 8.0), (40.0, 14.0)]),
                (CH_ARM2_ABD, &[(0.0, 8.0), (20.0, 14.0), (40.0, 8.0)]),
                (CH_SQUASH, &[(0.0, 1.0), (5.0, 1.014), (10.0, 1.0), (15.0, 1.014), (20.0, 1.0), (25.0, 1.014), (30.0, 1.0), (35.0, 1.014), (40.0, 1.0)]),
            ],
        ),
        // 2 攻击 · 起手：蓄力
        clip_from_defs(
            &DEFS,
            "攻击 · 起手",
            false,
            24.0,
            &[(0.0, "起势"), (14.0, "蓄力")],
            &[
                (CH_ROOT_X, &[(0.0, 0.0), (14.0, -6.0), (24.0, -4.0)]),
                (CH_ROOT_Y, &[(0.0, 92.0), (14.0, 86.0), (24.0, 88.0)]),
                (CH_PELVIS, &[(0.0, 0.0), (14.0, -8.0), (24.0, -5.0)]),
                (CH_SPINE, &[(0.0, 0.0), (14.0, -18.0), (24.0, -10.0)]),
                (CH_HEAD, &[(0.0, 0.0), (14.0, 8.0), (24.0, 4.0)]),
                (CH_ARM1_UP, &[(0.0, 30.0), (14.0, -120.0), (24.0, -135.0)]),
                (CH_ARM1_LOW, &[(0.0, 55.0), (14.0, 40.0), (24.0, 25.0)]),
                (CH_WRIST, &[(0.0, 15.0), (14.0, 30.0), (24.0, 35.0)]),
                (CH_ARM2_UP, &[(0.0, -20.0), (14.0, -45.0), (24.0, -50.0)]),
                (CH_ARM2_LOW, &[(0.0, 25.0), (14.0, 55.0), (24.0, 60.0)]),
                (CH_LEG1_UP, &[(0.0, 20.0), (14.0, 38.0), (24.0, 34.0)]),
                (CH_LEG1_LOW, &[(0.0, -15.0), (14.0, -45.0), (24.0, -40.0)]),
                (CH_LEG2_UP, &[(0.0, -25.0), (14.0, -42.0), (24.0, -40.0)]),
                (CH_LEG2_LOW, &[(0.0, 15.0), (14.0, 28.0), (24.0, 24.0)]),
                (CH_SQUASH, &[(0.0, 1.0), (8.0, 0.98), (14.0, 0.95), (24.0, 0.97)]),
                (CH_ROOT_Z, &[(0.0, 0.0), (14.0, -10.0), (24.0, -8.0)]),
                (CH_BODY_YAW, &[(0.0, 0.0), (14.0, -22.0), (24.0, -16.0)]),
                (CH_CHEST_YAW, &[(0.0, 0.0), (14.0, -34.0), (24.0, -26.0)]),
                (CH_HEAD_YAW, &[(0.0, 0.0), (14.0, 30.0), (24.0, 24.0)]),
                (CH_ARM1_ABD, &[(0.0, 10.0), (14.0, 42.0), (24.0, 52.0)]),
                (CH_ARM2_ABD, &[(0.0, 10.0), (14.0, 26.0), (24.0, 30.0)]),
                (CH_LEG1_ABD, &[(0.0, 4.0), (14.0, 10.0), (24.0, 12.0)]),
                (CH_LEG2_ABD, &[(0.0, 4.0), (14.0, 8.0), (24.0, 8.0)]),
                (CH_SLASH, &[(0.0, 0.0), (20.0, 0.0), (24.0, 0.15)]),
            ],
        ),
        // 3 攻击 · 斩击：挥砍 + 命中帧 + 刀光；故意留 2 个亚帧键和 1 处和起手的衔接差
        clip_from_defs(
            &DEFS,
            "攻击 · 斩击",
            false,
            20.0,
            &[(0.0, "起势"), (10.0, "命中"), (20.0, "收势")],
            &[
                (CH_ROOT_X, &[(0.0, -4.0), (6.0, 6.0), (12.0, 14.0), (20.0, 16.0)]),
                (CH_ROOT_Y, &[(0.0, 88.0), (6.0, 84.0), (12.0, 82.0), (20.0, 88.0)]),
                (CH_PELVIS, &[(0.0, -5.0), (6.0, 6.0), (12.0, 14.0), (20.0, 10.0)]),
                (CH_SPINE, &[(0.0, -4.0), (6.0, 14.0), (10.0, 28.0), (14.0, 22.0), (20.0, 12.0)]),
                (CH_HEAD, &[(0.0, 4.0), (6.0, -8.0), (12.0, -12.0), (20.0, -6.0)]),
                (CH_ARM1_UP, &[(0.0, -118.0), (4.0, -40.0), (8.0, 55.0), (10.0, 80.0), (14.0, 70.0), (20.0, 40.0)]),
                (CH_ARM1_LOW, &[(0.0, 28.0), (4.0, 30.0), (8.0, 20.0), (10.0, 10.0), (14.0, 22.0), (20.0, 40.0)]),
                (CH_WRIST, &[(0.0, 35.0), (4.0, 10.0), (8.0, -20.0), (9.6, -30.0), (14.0, -10.0), (20.0, 15.0)]),
                (CH_ARM2_UP, &[(0.0, -50.0), (6.0, 10.0), (12.0, 35.0), (20.0, 10.0)]),
                (CH_ARM2_LOW, &[(0.0, 60.0), (6.0, 35.0), (12.0, 20.0), (20.0, 40.0)]),
                (CH_LEG1_UP, &[(0.0, 34.0), (6.0, 46.0), (12.0, 40.0), (20.0, 30.0)]),
                (CH_LEG1_LOW, &[(0.0, -40.0), (6.0, -55.0), (12.0, -45.0), (20.0, -25.0)]),
                (CH_LEG2_UP, &[(0.0, -40.0), (6.0, -48.0), (12.0, -35.0), (20.0, -30.0)]),
                (CH_LEG2_LOW, &[(0.0, 24.0), (6.0, 36.0), (12.0, 30.0), (20.0, 20.0)]),
                (CH_SQUASH, &[(0.0, 0.97), (4.0, 1.02), (8.0, 1.06), (12.0, 1.03), (20.0, 1.0)]),
                (CH_HIT, &[(0.0, 0.0), (9.0, 0.0), (10.0, 1.0), (11.0, 0.0), (20.0, 0.0)]),
                (CH_ROOT_Z, &[(0.0, -8.0), (6.0, 2.0), (12.0, 20.0), (20.0, 16.0)]),
                (CH_BODY_YAW, &[(0.0, -16.0), (6.0, -4.0), (10.0, 14.0), (14.0, 20.0), (20.0, 12.0)]),
                (CH_CHEST_YAW, &[(0.0, -26.0), (4.0, -16.0), (8.0, 8.0), (10.0, 26.0), (14.0, 22.0), (20.0, 10.0)]),
                (CH_HEAD_YAW, &[(0.0, 24.0), (4.0, 14.0), (10.0, -6.0), (14.0, -12.0), (20.0, -8.0)]),
                (CH_ARM1_ABD, &[(0.0, 52.0), (4.0, 58.0), (8.0, 48.0), (10.0, 36.0), (14.0, 26.0), (20.0, 16.0)]),
                (CH_ARM2_ABD, &[(0.0, 30.0), (6.0, 34.0), (12.0, 24.0), (20.0, 16.0)]),
                (CH_LEG1_ABD, &[(0.0, 12.0), (6.0, 8.0), (12.0, 10.0), (20.0, 6.0)]),
                (CH_LEG2_ABD, &[(0.0, 8.0), (6.0, 6.0), (12.0, 12.0), (20.0, 8.0)]),
                (CH_SLASH, &[(0.0, 0.15), (6.0, 1.0), (10.0, 1.0), (14.0, 0.4), (20.0, 0.0)]),
            ],
        ),
        // 4 攻击 · 收招：回到站姿
        clip_from_defs(
            &DEFS,
            "攻击 · 收招",
            false,
            26.0,
            &[(0.0, "收势"), (14.0, "落稳")],
            &[
                (CH_ROOT_X, &[(0.0, 16.0), (12.0, 8.0), (26.0, 0.0)]),
                (CH_ROOT_Y, &[(0.0, 88.0), (8.0, 94.0), (14.0, 90.0), (26.0, 92.0)]),
                (CH_PELVIS, &[(0.0, 10.0), (12.0, 2.0), (26.0, 0.0)]),
                (CH_SPINE, &[(0.0, 12.0), (8.0, -4.0), (26.0, 0.0)]),
                (CH_HEAD, &[(0.0, -6.0), (10.0, 2.0), (26.0, 0.0)]),
                (CH_ARM1_UP, &[(0.0, 40.0), (10.0, 20.0), (26.0, 30.0)]),
                (CH_ARM1_LOW, &[(0.0, 40.0), (8.4, 62.0), (26.0, 55.0)]),
                (CH_WRIST, &[(0.0, 15.0), (10.0, 10.0), (26.0, 15.0)]),
                (CH_ARM2_UP, &[(0.0, 10.0), (10.0, -25.0), (26.0, -20.0)]),
                (CH_ARM2_LOW, &[(0.0, 40.0), (10.0, 30.0), (26.0, 25.0)]),
                (CH_LEG1_UP, &[(0.0, 30.0), (8.0, 18.0), (26.0, 20.0)]),
                (CH_LEG1_LOW, &[(0.0, -25.0), (8.0, -10.0), (26.0, -15.0)]),
                (CH_LEG2_UP, &[(0.0, -30.0), (8.0, -28.0), (26.0, -25.0)]),
                (CH_LEG2_LOW, &[(0.0, 20.0), (8.0, 10.0), (26.0, 15.0)]),
                (CH_SQUASH, &[(0.0, 1.0), (8.0, 0.98), (14.0, 1.015), (26.0, 1.0)]),
                (CH_ROOT_Z, &[(0.0, 16.0), (12.0, 8.0), (26.0, 0.0)]),
                (CH_BODY_YAW, &[(0.0, 12.0), (12.0, 4.0), (26.0, 0.0)]),
                (CH_CHEST_YAW, &[(0.0, 10.0), (8.0, 2.0), (26.0, 0.0)]),
                (CH_HEAD_YAW, &[(0.0, -8.0), (10.0, 0.0), (26.0, 0.0)]),
                (CH_ARM1_ABD, &[(0.0, 16.0), (10.0, 12.0), (26.0, 10.0)]),
                (CH_ARM2_ABD, &[(0.0, 16.0), (10.0, 12.0), (26.0, 10.0)]),
                (CH_LEG1_ABD, &[(0.0, 6.0), (8.0, 4.0), (26.0, 4.0)]),
                (CH_SLASH, &[(0.0, 0.3), (6.0, 0.1), (26.0, 0.0)]),
            ],
        ),
        // 5 受击：被打退
        clip_from_defs(
            &DEFS,
            "受击",
            false,
            18.0,
            &[(0.0, "待机"), (4.0, "受击"), (10.0, "后仰最深")],
            &[
                (CH_ROOT_X, &[(0.0, 0.0), (4.0, -7.0), (10.0, -10.0), (18.0, -4.0)]),
                (CH_ROOT_Y, &[(0.0, 92.0), (4.0, 88.0), (10.0, 90.0), (18.0, 92.0)]),
                (CH_PELVIS, &[(0.0, 0.0), (4.0, -14.0), (10.0, -8.0), (18.0, 0.0)]),
                (CH_SPINE, &[(0.0, 0.0), (4.0, -26.0), (12.0, -10.0), (18.0, 0.0)]),
                (CH_HEAD, &[(0.0, 0.0), (4.0, -18.0), (8.0, 6.0), (18.0, 0.0)]),
                (CH_ARM1_UP, &[(0.0, 30.0), (4.0, 55.0), (10.0, 40.0), (18.0, 30.0)]),
                (CH_ARM1_LOW, &[(0.0, 55.0), (4.0, 40.0), (10.0, 50.0), (18.0, 55.0)]),
                (CH_ARM2_UP, &[(0.0, -20.0), (4.0, -55.0), (10.0, -35.0), (18.0, -20.0)]),
                (CH_ARM2_LOW, &[(0.0, 25.0), (4.0, 45.0), (10.0, 35.0), (18.0, 25.0)]),
                (CH_LEG1_UP, &[(0.0, 20.0), (4.0, 10.0), (18.0, 20.0)]),
                (CH_LEG1_LOW, &[(0.0, -15.0), (4.0, -8.0), (18.0, -15.0)]),
                (CH_LEG2_UP, &[(0.0, -25.0), (4.0, -40.0), (18.0, -25.0)]),
                (CH_LEG2_LOW, &[(0.0, 15.0), (4.0, 28.0), (18.0, 15.0)]),
                (CH_ROOT_Z, &[(0.0, 0.0), (4.0, -10.0), (10.0, -14.0), (18.0, -4.0)]),
                (CH_BODY_YAW, &[(0.0, 0.0), (4.0, 10.0), (10.0, 6.0), (18.0, 0.0)]),
                (CH_CHEST_YAW, &[(0.0, 0.0), (4.0, 18.0), (12.0, 8.0), (18.0, 0.0)]),
                (CH_HEAD_YAW, &[(0.0, 0.0), (4.0, -14.0), (8.0, 6.0), (18.0, 0.0)]),
                (CH_ARM1_ABD, &[(0.0, 10.0), (4.0, 30.0), (10.0, 20.0), (18.0, 10.0)]),
                (CH_ARM2_ABD, &[(0.0, 10.0), (4.0, 32.0), (10.0, 22.0), (18.0, 10.0)]),
                (CH_SQUASH, &[(0.0, 1.0), (3.0, 0.96), (10.0, 1.0), (18.0, 1.0)]),
            ],
        ),
    ]
}

// ── 快照 / 状态 ───────────────────────────────────────────────

#[derive(Clone)]
pub struct Snapshot {
    pub clips: Vec<Clip>,
    pub seq: Vec<usize>,
    /// 最近一次裁剪的剪口姿势差 / 描述：跟着快照一起撤销重做，避免撤销后还挂着「已裁剪」的旧结论
    pub last_cut_delta: Option<f32>,
    pub last_cut_desc: Option<String>,
    /// 第十一轮：自定义骨架的几何体快照（加骨 / 删骨 / 改骨前先存一份；内置骨架为 None）
    pub custom_skel: Option<crate::skeleton::Skeleton>,
}

/// 第十一轮：会话内自建 / 导入的骨架——一份可改的 `Skeleton` + 它自己的动作库 / 序列 / 当前动作。
/// 切回内置模板时 `clips / seq / cur` 暂存在这里，再切回自定义骨架时原样恢复。
pub struct CustomRig {
    pub skel: crate::skeleton::Skeleton,
    pub clips: Vec<Clip>,
    pub seq: Vec<usize>,
    pub cur: usize,
    /// 第一次「复制当前骨架为自定义」时的来源模板（Toast / 文档里说明用）
    pub origin: crate::skeleton::RigId,
}

/// 帧数显示：去掉浮点尾巴（9.999998 → 10），非整帧保留两位
pub fn fmt_frames(v: f32) -> String {
    if (v - v.round()).abs() < 0.02 {
        format!("{:.0}", v.round())
    } else {
        format!("{:.2}", v)
    }
}

pub struct KeyDrag {
    /// 按下时的指针输出帧
    pub start_frame: f32,
    /// (通道, 关键帧下标, 起始帧)
    pub origins: Vec<(usize, usize, f32)>,
    pub moved: bool,
}

/// 曲线编辑器里拖动关键帧点：同时改帧与值（快照在按下时打）。
pub struct CurveDrag {
    pub ch: usize,
    pub key: usize,
    /// 按下时的指针输出帧 → 源帧（warp 反解，拖动时按源帧差平移）
    pub press_src: f32,
    pub press_val: f32,
    pub orig_src: f32,
    pub orig_value: f32,
    /// 按下瞬间曲线带冻结的纵轴范围：拖动中键值会变，纵轴若跟着自动取景会正反馈飞天
    pub lo: f32,
    pub hi: f32,
    pub moved: bool,
}

/// 曲线编辑器里拖动贝塞尔手柄。
pub struct EaseDrag {
    pub ch: usize,
    pub key: usize,
    /// 0 = 出手柄（指向下一键）· 1 = 入手柄（回指上一键）
    pub side: u8,
    pub moved: bool,
}

#[derive(Clone)]
pub struct Check {
    pub ok: bool,
    pub title: String,
    pub detail: String,
    pub fix: Fix,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    None,
    Snap,
    LoopSeam,
    AlignAll,
}

/// 3D 舞台轨道相机：水平角（弧度；0 = 正前看脸，负值转到角色右侧）、俯仰角（弧度，>0 俯视）、距离（cm）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cam {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
}

/// 默认 3/4 透视视角；其余是镜头预设（yaw / pitch / dist）。
pub const CAM_DEFAULT: Cam = Cam { yaw: -0.62, pitch: 0.22, dist: 470.0 };
pub const CAM_FRONT: Cam = Cam { yaw: 0.0, pitch: 0.14, dist: 460.0 };
pub const CAM_SIDE: Cam = Cam { yaw: -1.5708, pitch: 0.14, dist: 460.0 };
pub const CAM_TOP: Cam = Cam { yaw: -0.55, pitch: 1.12, dist: 500.0 };
pub const CAM_BACK: Cam = Cam { yaw: 3.1416, pitch: 0.18, dist: 460.0 };

impl Cam {
    /// 夹到合法范围（非有限值兜底回默认；yaw 绕回 (−π, π]）。
    pub fn clamp(&mut self) {
        if !self.yaw.is_finite() {
            self.yaw = CAM_DEFAULT.yaw;
        }
        if !self.pitch.is_finite() {
            self.pitch = CAM_DEFAULT.pitch;
        }
        if !self.dist.is_finite() {
            self.dist = CAM_DEFAULT.dist;
        }
        let pi = std::f32::consts::PI;
        self.yaw = (self.yaw + pi).rem_euclid(pi * 2.0) - pi;
        self.pitch = self.pitch.clamp(-0.12, 1.40);
        self.dist = self.dist.clamp(200.0, 900.0);
    }

    /// 和某个预设「是不是同一个角度」（只比 yaw / pitch，滚轮推拉过距离仍算同一预设）。
    pub fn same_dir(&self, o: &Cam) -> bool {
        let dy = (self.yaw - o.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        dy.abs() < 0.03 && (self.pitch - o.pitch).abs() < 0.03
    }
}

/// 第十一轮：让一个 Clip 的通道列和骨架 `defs` 对齐（第 i 列的名字 / 类型 / 默认值 / 单位 / 范围以骨架为准；
/// 已有的关键帧保留，多出来的通道列删掉，缺的列补成空通道）。读档 / 导入 glTF 时用。
pub fn refit_clip(cl: &mut Clip, skel: &crate::skeleton::Skeleton) {
    let nch = skel.defs.len();
    for i in 0..nch {
        let d = skel.defs[i];
        if i < cl.channels.len() {
            let ch = &mut cl.channels[i];
            ch.name = d.0;
            ch.kind = d.1;
            ch.default = d.2;
            ch.unit = d.3;
            ch.min = d.4;
            ch.max = d.5;
        } else {
            cl.channels.push(Channel {
                name: d.0,
                kind: d.1,
                default: d.2,
                unit: d.3,
                min: d.4,
                max: d.5,
                keys: Vec::new(),
            });
        }
    }
    cl.channels.truncate(nch);
    if !cl.base_len.is_finite() || cl.base_len < 0.05 {
        cl.base_len = 30.0;
    }
}

/// 第十一轮：给骨架造一个「静止姿势」动作（每通道 0 帧 / `len` 帧各一个默认值关键帧）。
pub fn rest_clip(skel: &crate::skeleton::Skeleton, name: &'static str, len: f32) -> Clip {
    let len = len.max(0.05);
    let channels = skel
        .defs
        .iter()
        .map(|d| Channel {
            name: d.0,
            kind: d.1,
            default: d.2,
            unit: d.3,
            min: d.4,
            max: d.5,
            keys: vec![
                Key::new(0.0, d.2, Interp::Smooth),
                Key::new(len, d.2, Interp::Smooth),
            ],
        })
        .collect();
    Clip {
        name,
        looped: true,
        base_len: len,
        channels,
        warps: Vec::new(),
        pose_tags: Vec::new(),
    }
}

/// 第十一轮：glTF 导入后的两份自动示例动作（待机 + 摆臂）。
pub fn import_demo_clips(skel: &crate::skeleton::Skeleton) -> Vec<Clip> {
    let mut idle = rest_clip(skel, intern("导入 · 待机"), 30.0);
    // 待机里让根骨上下轻轻起伏 2cm（没有根骨上下通道就跳过）
    if let Some((ci, _)) = skel
        .defs
        .iter()
        .enumerate()
        .find(|(_, d)| d.0.contains("上下"))
    {
        let d = skel.defs[ci].2;
        if ci < idle.channels.len() {
            idle.channels[ci].keys = vec![
                Key::new(0.0, d, Interp::Smooth),
                Key::new(15.0, d + 2.0, Interp::Smooth),
                Key::new(30.0, d, Interp::Smooth),
            ];
        }
    }
    let mut wave = rest_clip(skel, intern("导入 · 摆臂"), 30.0);
    let sw = skel.default_channel.min(wave.channels.len().saturating_sub(1));
    if sw < wave.channels.len() {
        let d = skel.defs[sw].2;
        wave.channels[sw].keys = vec![
            Key::new(0.0, d - 22.0, Interp::Smooth),
            Key::new(15.0, d + 22.0, Interp::Smooth),
            Key::new(30.0, d - 22.0, Interp::Smooth),
        ];
    }
    // 同骨的第二条旋转通道也跟着摆一点，动作更像人
    if let Some(ci) = skel
        .defs
        .iter()
        .enumerate()
        .skip(sw + 1)
        .find(|(_, d)| d.1 == Kind::Rot && !d.0.contains("根"))
        .map(|(i, _)| i)
    {
        if ci < wave.channels.len() {
            let d = skel.defs[ci].2;
            wave.channels[ci].keys = vec![
                Key::new(0.0, d, Interp::Smooth),
                Key::new(15.0, d + 14.0, Interp::Smooth),
                Key::new(30.0, d, Interp::Smooth),
            ];
        }
    }
    vec![idle, wave]
}

pub struct AnimState {
    /// 第十轮：当前骨架模板（人形 / 四臂魔像 / 突击坦克）——动作库、通道表、3D 渲染都由它决定；第十一轮加 `Custom`
    pub rig: crate::skeleton::RigId,
    /// 第十一轮：自定义骨架（`rig == Custom` 时 `clips / seq / cur` 是当前生效的那份，这里存着骨架本身 + 切走前的暂存）
    pub custom: Option<CustomRig>,
    pub clips: Vec<Clip>,
    /// 剪辑序列：引用 clips 的下标，连招 / 过场按顺序拼起来
    pub seq: Vec<usize>,
    pub cur: usize,
    pub search: String,
    // 播放
    pub time: f32,
    pub playing: bool,
    pub looping: bool,
    pub speed: f32,
    // 剪辑区间（输出帧）
    pub in_f: f32,
    pub out_f: f32,
    // 编辑
    pub snap: bool,
    pub active_channel: Option<usize>,
    /// 剪辑序列条里「键盘选中的那一段」（`seq` 的下标；Alt+←/→ 挪它）
    pub seq_sel: Option<usize>,
    pub onion: bool,
    pub trail: bool,
    /// 时间轴刻度尺下方那条「关键姿势缩略图带」开不开
    pub show_thumbs: bool,
    pub undo_stack: Vec<Snapshot>,
    pub redo_stack: Vec<Snapshot>,
    pub drag: Option<KeyDrag>,
    /// 0 无 / 1 刻度尺 scrub / 2 拖入点 / 3 拖出点
    pub drag_mode: u8,
    /// 时间轴水平缩放：1.0 = 全片铺满，最大 `TL_ZOOM_MAX`
    pub tl_zoom: f32,
    /// 时间轴视野起点（输出帧）
    pub tl_scroll: f32,
    /// 曲线编辑器带开不开
    pub show_curve: bool,
    /// 曲线带里正在拖的关键帧 / 手柄
    pub curve_drag: Option<CurveDrag>,
    pub ease_drag: Option<EaseDrag>,
    /// 曲线带里固定叠加显示的其它通道（下标 = 通道号；长度 = 当前骨架通道数）
    pub curve_pins: Vec<bool>,
    /// 刻度尺上 Alt+拖动框选缩放的预览区间（输出帧，起止两点）
    pub zoom_box: Option<(f32, f32)>,
    /// 3D 舞台轨道相机 + 转台自动环绕（环绕不落盘）
    pub cam: Cam,
    pub cam_spin: bool,
    pub last_cut_delta: Option<f32>,
    pub last_cut_desc: Option<String>,
}

impl AnimState {
    /// 默认状态：人形剑士模板（和第五～九轮完全一样：6 个内置动作、25 通道、默认停在斩击 F10）。
    pub fn new() -> Self {
        Self::for_rig(crate::skeleton::RigId::Humanoid)
    }

    /// 当前骨架定义（骨骼树 / 形状 / 挂点 / 特效表）。内置模板返回 `'static` 引用，自定义骨架借用 `self.custom`。
    pub fn skeleton(&self) -> &crate::skeleton::Skeleton {
        use crate::skeleton::RigId;
        if self.rig == RigId::Custom {
            if let Some(c) = &self.custom {
                return &c.skel;
            }
            return crate::skeleton::skeleton(RigId::Humanoid);
        }
        crate::skeleton::skeleton(self.rig)
    }

    /// 当前是不是自定义骨架（右侧「骨骼 · 改骨」/「挂点特效」卡只有它可写；内置骨架只读）
    pub fn is_custom(&self) -> bool {
        self.rig == crate::skeleton::RigId::Custom && self.custom.is_some()
    }

    /// 自定义骨架的可写引用（内置 / 自定义骨架都允许调用？不——只有自定义；内置返回 None）
    pub fn custom_mut(&mut self) -> Option<&mut CustomRig> {
        if self.rig == crate::skeleton::RigId::Custom {
            self.custom.as_mut()
        } else {
            None
        }
    }

    /// 按某个骨架模板造一份全新的动画状态（动作库 / 剪辑序列 / 默认动作 / 默认通道都来自骨架定义）。
    /// 传 `RigId::Custom` 会回落到人形模板（自定义骨架请走 `switch_to_custom` / 读档）。
    pub fn for_rig(rig: crate::skeleton::RigId) -> Self {
        use crate::skeleton::RigId;
        let rig = if rig == RigId::Custom { RigId::Humanoid } else { rig };
        let clips = match rig {
            RigId::Humanoid => build_humanoid_clips(),
            other => crate::skeleton::build_clips(other),
        };
        let sk = crate::skeleton::skeleton(rig);
        let seq = match rig {
            RigId::Humanoid => vec![CLIP_IDLE, CLIP_WINDUP, CLIP_SLASH, CLIP_RECOVER, CLIP_IDLE],
            other => crate::skeleton::default_seq(other),
        };
        let cur = match rig {
            RigId::Humanoid => CLIP_SLASH,
            other => crate::skeleton::default_clip(other),
        }
        .min(clips.len().saturating_sub(1));
        let nch = clips.first().map(|c| c.channels.len()).unwrap_or(0);
        let dc = sk.default_channel.min(nch.saturating_sub(1));
        Self::assemble(rig, None, clips, seq, cur, nch, dc)
    }

    /// 组装一份 AnimState（所有字段的默认视图偏好；`for_rig` / `switch_rig` / `switch_to_custom` 共用）。
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        rig: crate::skeleton::RigId,
        custom: Option<CustomRig>,
        clips: Vec<Clip>,
        seq: Vec<usize>,
        cur: usize,
        nch: usize,
        default_channel: usize,
    ) -> Self {
        let mut s = Self {
            rig,
            custom,
            clips,
            seq,
            cur,
            search: String::new(),
            time: 0.0,
            playing: true,
            looping: true,
            speed: 1.0,
            in_f: 0.0,
            out_f: 20.0,
            snap: true,
            active_channel: if nch == 0 { None } else { Some(default_channel) },
            seq_sel: None,
            onion: true,
            trail: true,
            show_thumbs: true,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            drag: None,
            drag_mode: 0,
            tl_zoom: 1.0,
            tl_scroll: 0.0,
            show_curve: true,
            curve_drag: None,
            ease_drag: None,
            curve_pins: vec![false; nch],
            zoom_box: None,
            cam: CAM_DEFAULT,
            cam_spin: false,
            last_cut_delta: None,
            last_cut_desc: None,
        };
        s.out_f = s.clips[s.cur].len_out();
        s.seq_sel = s.seq.iter().position(|&c| c == s.cur);
        s
    }

    /// 视图偏好（切骨架 / 复制骨架时保留的 10 项）
    fn keep_prefs(&self) -> (bool, bool, bool, bool, bool, f32, f32, Cam, f32, bool) {
        (
            self.snap,
            self.onion,
            self.trail,
            self.show_thumbs,
            self.show_curve,
            self.tl_zoom,
            self.tl_scroll,
            self.cam,
            self.speed,
            self.looping,
        )
    }
    fn apply_prefs(&mut self, k: (bool, bool, bool, bool, bool, f32, f32, Cam, f32, bool)) {
        self.snap = k.0;
        self.onion = k.1;
        self.trail = k.2;
        self.show_thumbs = k.3;
        self.show_curve = k.4;
        self.tl_zoom = k.5;
        self.tl_scroll = k.6;
        self.cam = k.7;
        self.speed = k.8;
        self.looping = k.9;
        self.playing = true;
        self.tl_clamp();
    }

    /// 切换骨架模板：整套动作库 / 剪辑序列 / 当前动作 / 选中通道换成新骨架的示例；
    /// 视图偏好（吸附 / 洋葱皮 / 轨迹 / 缩略图 / 曲线带 / 缩放平移 / 镜头 / 速度 / 循环）保留。
    /// 切到 `RigId::Custom` = 调 `switch_to_custom()`（复制当前骨架为自定义）。切换会清空撤销栈。
    pub fn switch_rig(&mut self, rig: crate::skeleton::RigId) -> String {
        use crate::skeleton::RigId;
        if rig == self.rig {
            return String::new();
        }
        if rig == RigId::Custom {
            return self.switch_to_custom();
        }
        // 从自定义骨架切走：把当前动作库 / 序列 / 当前动作暂存进 custom，回来时原样恢复
        if self.rig == RigId::Custom {
            if let Some(c) = self.custom.as_mut() {
                c.clips = self.clips.clone();
                c.seq = self.seq.clone();
                c.cur = self.cur;
            }
        }
        let keep = self.keep_prefs();
        let custom = self.custom.take();
        let mut n = Self::for_rig(rig);
        n.custom = custom;
        n.apply_prefs(keep);
        *self = n;
        let sk = self.skeleton();
        format!(
            "骨架已切到「{}」· {} 根骨 · {} 通道 · {} 个示例动作（动作库 / 时间轴 / 3D 舞台一起换）",
            sk.name,
            sk.bones.len(),
            sk.defs.len(),
            self.clips.len()
        )
    }

    /// 第十一轮：把当前骨架复制成一份可编辑的自定义骨架并切过去。
    /// 第一次调用会 clone 当前内置模板的骨骼 / 通道 / 特效表 + 动作库；之后再调用会切回上次那份自定义骨架
    /// （包括它自己的动作库和改过的骨骼）。内置模板本身永远不动。
    pub fn switch_to_custom(&mut self) -> String {
        use crate::skeleton::RigId;
        if self.rig == RigId::Custom {
            return String::new();
        }
        let keep = self.keep_prefs();
        // 第一次：clone 当前内置模板；之后：原样取回上次那份自定义骨架（不能拿内置模板覆盖它！）
        let (skel, origin, clips, seq, cur) = match &self.custom {
            Some(c) => (
                c.skel.clone(),
                c.origin,
                c.clips.clone(),
                c.seq.clone(),
                c.cur.min(c.clips.len().saturating_sub(1)),
            ),
            None => {
                let mut sk = self.skeleton().clone();
                sk.rig = RigId::Custom;
                sk.name = intern(format!("自定义 · {}", sk.name));
                (sk, self.rig, self.clips.clone(), self.seq.clone(), self.cur)
            }
        };
        let nch = clips.first().map(|c| c.channels.len()).unwrap_or(0);
        let dc = skel.default_channel.min(nch.saturating_sub(1));
        let n = self.custom.is_some();
        let cr = CustomRig {
            skel,
            clips: clips.clone(),
            seq: seq.clone(),
            cur,
            origin,
        };
        let mut s = Self::assemble(RigId::Custom, Some(cr), clips, seq, cur, nch, dc);
        s.apply_prefs(keep);
        *self = s;
        let sk = self.skeleton();
        if n {
            format!(
                "骨架已切回「{}」· {} 根骨 · {} 通道（你之前改的都在）",
                sk.name,
                sk.bones.len(),
                sk.defs.len()
            )
        } else {
            format!(
                "已复制当前骨架为「{}」· {} 根骨 · {} 通道 · 接下来在右侧「骨骼 · 改骨」里随便改（内置模板不动）",
                sk.name,
                sk.bones.len(),
                sk.defs.len()
            )
        }
    }

    /// 第十一轮：往自定义骨架的第 `parent` 根骨末端加一根子骨（自动配一个摆角通道，每个动作库里的 Clip 同步多一列关键帧）。
    /// 加之前先存撤销快照。返回 Toast 一句话。
    pub fn add_bone(&mut self, parent: usize) -> String {
        if !self.is_custom() {
            return "内置骨架只读：先点「复制为自定义骨架」再加骨".into();
        }
        self.snapshot();
        let Some((bi, ch, ch_name, n_defs)) = (|| {
            let c = self.custom.as_mut()?;
            let (bi, ch) = c.skel.push_child_bone(parent)?;
            let def = c.skel.defs[ch];
            Some((bi, ch, def.0, def))
        })() else {
            self.undo_stack.pop();
            return "加骨失败：父骨下标越界".into();
        };
        for cl in &mut self.clips {
            cl.channels.push(Channel {
                name: ch_name,
                kind: n_defs.1,
                default: n_defs.2,
                unit: n_defs.3,
                min: n_defs.4,
                max: n_defs.5,
                keys: Vec::new(),
            });
        }
        self.curve_pins.resize(self.clips[self.cur].channels.len(), false);
        self.active_channel = Some(ch);
        self.sync_custom();
        format!(
            "已加骨 #{}「{}」（挂在 #{} 末端）· 新增通道 #{}「{}」· 现在 {} 根骨 / {} 通道",
            bi,
            self.skeleton().bones[bi].name,
            parent,
            ch,
            ch_name,
            self.skeleton().bones.len(),
            self.skeleton().defs.len()
        )
    }

    /// 第十一轮：删自定义骨架的第 `rb` 根骨（根骨不能删）；通道 / 挂点特效 / 关键帧列表同步重排。删之前存撤销快照。
    pub fn remove_bone(&mut self, rb: usize) -> String {
        if !self.is_custom() {
            return "内置骨架只读：先点「复制为自定义骨架」再删骨".into();
        }
        if rb >= self.skeleton().bones.len() {
            return "删骨失败：骨下标越界".into();
        }
        if self.skeleton().bones[rb].parent.is_none() {
            return format!(
                "「{}」是根骨，不能删——它是整棵树的锚点（位置 + 朝向）",
                self.skeleton().bones[rb].name
            );
        }
        self.snapshot();
        let name = self.skeleton().bones[rb].name;
        let removed = match self.custom.as_mut().and_then(|c| c.skel.remove_bone(rb)) {
            Some(r) => r,
            None => {
                self.undo_stack.pop();
                return "删骨失败：骨架至少留一根根骨".into();
            }
        };
        for cl in &mut self.clips {
            for &ch in removed.iter().rev() {
                if ch < cl.channels.len() {
                    cl.channels.remove(ch);
                }
            }
        }
        let nch = self.clips.get(self.cur).map(|c| c.channels.len()).unwrap_or(0);
        let mut pins = vec![false; nch];
        for (i, p) in self.curve_pins.iter().enumerate() {
            if removed.contains(&i) {
                continue;
            }
            let ni = i - removed.iter().filter(|&&r| r < i).count();
            if ni < nch {
                pins[ni] = *p;
            }
        }
        self.curve_pins = pins;
        if let Some(ch) = self.active_channel {
            self.active_channel = if removed.contains(&ch) {
                None
            } else {
                let ni = ch - removed.iter().filter(|&&r| r < ch).count();
                if ni < nch { Some(ni) } else { None }
            };
        }
        self.curve_drag = None;
        self.ease_drag = None;
        self.sync_custom();
        format!(
            "已删骨「{}」· 顺带移除 {} 个独占通道 · 现在 {} 根骨 / {} 通道（Ctrl+Z 可撤销）",
            name,
            removed.len(),
            self.skeleton().bones.len(),
            self.skeleton().defs.len()
        )
    }

    /// 第十一轮：把一份自定义骨架（读档 / 导入 glTF 用）装进当前状态并切到 `RigId::Custom`。
    /// 每个 Clip 的通道先按骨架 `defs` 对齐（第 `i` 列 = `defs[i]` 的名字 / 类型 / 默认值 / 单位 / 范围）。
    /// `clips` 为空时补一个「自定义 · 待机」静止动作；`seq` 里越界的下标过滤掉。
    pub fn load_custom(
        &mut self,
        skel: crate::skeleton::Skeleton,
        origin: crate::skeleton::RigId,
        mut clips: Vec<Clip>,
        seq: Vec<usize>,
        cur: usize,
    ) {
        use crate::skeleton::RigId;
        let keep = self.keep_prefs();
        if clips.is_empty() {
            clips.push(rest_clip(&skel, intern("自定义 · 待机"), 30.0));
        }
        for cl in &mut clips {
            refit_clip(cl, &skel);
        }
        let nch = skel.defs.len();
        let mut seq: Vec<usize> = seq.into_iter().filter(|&c| c < clips.len()).collect();
        if seq.is_empty() {
            seq.push(0);
        }
        let cur = cur.min(clips.len() - 1);
        let dc = skel.default_channel.min(nch.saturating_sub(1));
        let cr = CustomRig {
            skel,
            clips: clips.clone(),
            seq: seq.clone(),
            cur,
            origin,
        };
        let mut s = Self::assemble(RigId::Custom, Some(cr), clips, seq, cur, nch, dc);
        s.apply_prefs(keep);
        *self = s;
    }

    /// 第十一轮：导入 glTF 骨架——整份替换当前自定义骨架（内置模板不动），动作库换成两份自动生成的示例：
    /// 「导入 · 待机」（静止姿势）与「导入 · 摆臂」（默认摆角通道 ±22° 来回，让人一眼看到骨架能动）。
    pub fn import_custom(&mut self, skel: crate::skeleton::Skeleton, origin: crate::skeleton::RigId) -> String {
        use crate::skeleton::RigId;
        let clips = import_demo_clips(&skel);
        let name = skel.name.to_string();
        let nb = skel.bones.len();
        let nch = skel.defs.len();
        self.load_custom(skel, origin, clips, vec![0, 1, 0], 1);
        let _ = RigId::Custom;
        format!(
            "已导入「{}」· {} 根骨 · {} 通道 · 已切到自定义骨架（右侧「骨骼 · 改骨」里能改，Ctrl+S 才存进工程）",
            name, nb, nch
        )
    }

    /// 自定义骨架编辑后把 `clips/seq/cur` 同步进 `custom` 暂存（切走再切回不丢）。
    pub fn sync_custom(&mut self) {
        if self.rig == crate::skeleton::RigId::Custom {
            if let Some(c) = self.custom.as_mut() {
                c.clips = self.clips.clone();
                c.seq = self.seq.clone();
                c.cur = self.cur;
            }
        }
    }

    pub fn clip(&self) -> &Clip {
        &self.clips[self.cur]
    }

    pub fn len(&self) -> f32 {
        self.clips[self.cur].len_out().max(0.01)
    }

    // ── 撤销 / 重做 ────────────────────────────────────────────
    pub fn snapshot(&mut self) {
        self.undo_stack.push(Snapshot {
            clips: self.clips.clone(),
            seq: self.seq.clone(),
            last_cut_delta: self.last_cut_delta,
            last_cut_desc: self.last_cut_desc.clone(),
            custom_skel: self.custom.as_ref().map(|c| c.skel.clone()),
        });
        if self.undo_stack.len() > 80 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        if let Some(s) = self.undo_stack.pop() {
            self.redo_stack.push(Snapshot {
                clips: self.clips.clone(),
                seq: self.seq.clone(),
                last_cut_delta: self.last_cut_delta,
                last_cut_desc: self.last_cut_desc.clone(),
                custom_skel: self.custom.as_ref().map(|c| c.skel.clone()),
            });
            self.clips = s.clips;
            self.seq = s.seq;
            self.last_cut_delta = s.last_cut_delta;
            self.last_cut_desc = s.last_cut_desc;
            if let (Some(c), Some(sk)) = (self.custom.as_mut(), s.custom_skel) {
                c.skel = sk;
            }
            let nch = self.clips[self.cur.min(self.clips.len() - 1)].channels.len();
            self.curve_pins.resize(nch, false);
            self.cur = self.cur.min(self.clips.len() - 1);
            self.seq_sel = self.seq_sel.filter(|&s| s < self.seq.len());
            self.drag = None;
            self.clamp_view();
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(s) = self.redo_stack.pop() {
            self.undo_stack.push(Snapshot {
                clips: self.clips.clone(),
                seq: self.seq.clone(),
                last_cut_delta: self.last_cut_delta,
                last_cut_desc: self.last_cut_desc.clone(),
                custom_skel: self.custom.as_ref().map(|c| c.skel.clone()),
            });
            self.clips = s.clips;
            self.seq = s.seq;
            self.last_cut_delta = s.last_cut_delta;
            self.last_cut_desc = s.last_cut_desc;
            if let (Some(c), Some(sk)) = (self.custom.as_mut(), s.custom_skel) {
                c.skel = sk;
            }
            let nch = self.clips[self.cur.min(self.clips.len() - 1)].channels.len();
            self.curve_pins.resize(nch, false);
            self.cur = self.cur.min(self.clips.len() - 1);
            self.seq_sel = self.seq_sel.filter(|&s| s < self.seq.len());
            self.drag = None;
            self.clamp_view();
            true
        } else {
            false
        }
    }

    pub fn clamp_view(&mut self) {
        let l = self.len();
        self.tl_clamp();
        self.out_f = self.out_f.clamp(0.0, l);
        self.in_f = self.in_f.clamp(0.0, self.out_f);
        if self.in_f == self.out_f {
            self.in_f = (self.out_f - 1.0).max(0.0);
        }
        self.time = self.time.clamp(0.0, l);
        if let Some(ch) = self.active_channel {
            if ch >= self.clips[self.cur].channels.len() {
                self.active_channel = None;
            }
        }
    }

    // ── 时间轴视野：缩放 / 平移 ────────────────────────────────
    /// 当前视野宽度（输出帧）。zoom = 1 时等于全片长度。
    pub fn tl_span(&self) -> f32 {
        let l = self.len();
        (l / self.tl_zoom.clamp(TL_ZOOM_MIN, TL_ZOOM_MAX)).clamp(0.25, l)
    }

    /// 当前视野右端（输出帧）。
    pub fn tl_end(&self) -> f32 {
        (self.tl_scroll + self.tl_span()).min(self.len())
    }

    pub fn tl_clamp(&mut self) {
        let l = self.len();
        self.tl_zoom = self.tl_zoom.clamp(TL_ZOOM_MIN, TL_ZOOM_MAX);
        let span = self.tl_span();
        self.tl_scroll = self.tl_scroll.clamp(0.0, (l - span).max(0.0));
    }

    /// 以 `anchor`（输出帧）为不动点缩放到 `z`：缩放前后该帧在屏幕上的相对位置不变。
    pub fn tl_set_zoom(&mut self, z: f32, anchor: f32) {
        let l = self.len();
        let z = z.clamp(TL_ZOOM_MIN, TL_ZOOM_MAX);
        let anchor = anchor.clamp(0.0, l);
        let old_span = self.tl_span();
        let rel = if old_span > 0.0 {
            ((anchor - self.tl_scroll) / old_span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.tl_zoom = z;
        let span = self.tl_span();
        self.tl_scroll = (anchor - rel * span).clamp(0.0, (l - span).max(0.0));
    }

    /// 平移视野 `delta_f` 帧（正 = 往后看）。
    pub fn tl_pan(&mut self, delta_f: f32) {
        let l = self.len();
        let span = self.tl_span();
        self.tl_scroll = (self.tl_scroll + delta_f).clamp(0.0, (l - span).max(0.0));
    }

    /// 回到全片铺满。
    pub fn tl_fit(&mut self) {
        self.tl_zoom = 1.0;
        self.tl_scroll = 0.0;
    }

    /// 框选缩放：把 [a, b]（输出帧）拉满视野，受 `TL_ZOOM_MAX` 限制；选得太窄就按上限缩放并居中。
    pub fn tl_zoom_range(&mut self, a: f32, b: f32) {
        let l = self.len();
        let (lo, hi) = (a.min(b).clamp(0.0, l), a.max(b).clamp(0.0, l));
        let sel = (hi - lo).max(l / TL_ZOOM_MAX);
        let z = (l / sel).clamp(TL_ZOOM_MIN, TL_ZOOM_MAX);
        self.tl_zoom = z;
        let span = self.tl_span();
        let center = (lo + hi) * 0.5;
        self.tl_scroll = (center - span * 0.5).clamp(0.0, (l - span).max(0.0));
        self.tl_clamp();
    }

    /// 播放头跑出视野时翻页（留 12% 左边距）。zoom = 1 时无事发生。
    pub fn tl_ensure_visible(&mut self) {
        if self.tl_zoom <= 1.001 {
            return;
        }
        let s = self.tl_scroll;
        let e = self.tl_end();
        let t = self.time;
        if t < s || t > e {
            let span = self.tl_span();
            let l = self.len();
            self.tl_scroll = (t - span * 0.12).clamp(0.0, (l - span).max(0.0));
        }
    }

    // ── 播放 ──────────────────────────────────────────────────
    pub fn tick(&mut self, dt: f32) {
        if !self.playing || self.drag.is_some() || self.drag_mode != 0 {
            return;
        }
        self.time += dt * FPS * self.speed;
        let l = self.len();
        if self.time > l {
            if self.looping {
                self.time %= l;
                if self.tl_zoom > 1.001 {
                    // 循环回到开头，视野也回到开头
                    self.tl_scroll = 0.0;
                }
            } else {
                self.time = l;
                self.playing = false;
            }
        }
        self.tl_ensure_visible();
    }

    pub fn stop_toggle(&mut self) {
        self.playing = !self.playing;
    }

    pub fn rewind(&mut self) {
        self.time = 0.0;
        self.playing = true;
    }

    pub fn step_frame(&mut self, d: f32) {
        self.playing = false;
        let base = if d > 0.0 { self.time.floor() } else { self.time.ceil() };
        self.time = (base + d).clamp(0.0, self.len());
        self.tl_ensure_visible();
    }

    // ── 选择 ──────────────────────────────────────────────────
    pub fn select_clip(&mut self, idx: usize) {
        if idx >= self.clips.len() {
            return;
        }
        self.cur = idx;
        self.time = 0.0;
        self.drag = None;
        self.drag_mode = 0;
        self.clips[self.cur].clear_selection();
        self.in_f = 0.0;
        self.out_f = self.len();
        let dflt = self.skeleton().default_channel;
        self.active_channel = Some(dflt.min(self.clips[idx].channels.len().saturating_sub(1)));
        self.playing = true;
        self.seq_sel = self.seq.iter().position(|&c| c == idx);
        // 第八轮 C：切动作保留时间轴缩放 / 平移（只做越界收敛，不再 tl_fit 打回全片）
        self.tl_clamp();
        self.curve_drag = None;
        self.ease_drag = None;
        self.zoom_box = None;
    }

    pub fn toggle_loop(&mut self) {
        self.snapshot();
        self.clips[self.cur].looped = !self.clips[self.cur].looped;
    }

    // ── 关键帧编辑 ────────────────────────────────────────────
    /// 在播放头给指定通道打关键帧（已有同帧则更新值）。返回描述。
    pub fn add_key(&mut self, ch: usize) -> String {
        let src = inv_map(self.time, &self.clip().warps, self.clip().base_len);
        let value = self.clip().sample_src(ch, src);
        let kind = self.clip().channels[ch].kind;
        let name = self.clip().channels[ch].name;
        let unit = self.clip().channels[ch].unit;
        self.snapshot();
        let clip = &mut self.clips[self.cur];
        clip.clear_selection();
        let interp = if kind == Kind::Event {
            Interp::Step
        } else {
            Interp::Smooth
        };
        if let Some(k) = clip.channels[ch]
            .keys
            .iter_mut()
            .find(|k| (k.frame - src).abs() < 0.01)
        {
            k.value = value;
            k.selected = true;
        } else {
            let mut nk = Key::new(src, value, interp);
            nk.selected = true;
            clip.channels[ch].keys.push(nk);
            clip.sort_all();
        }
        format!("已在 F{:.0} 为「{}」打关键帧 = {:.2}{}", self.time.round(), name, value, unit)
    }

    pub fn delete_selected(&mut self) -> String {
        let n = self.clip().selected_count();
        if n == 0 {
            return "没有选中的关键帧".into();
        }
        self.snapshot();
        let clip = &mut self.clips[self.cur];
        let mut removed = 0;
        for c in &mut clip.channels {
            let before = c.keys.len();
            c.keys.retain(|k| !k.selected);
            removed += before - c.keys.len();
        }
        format!("已删除 {} 个关键帧（Ctrl+Z 可撤销）", removed)
    }

    /// 一键卡帧：把亚帧关键帧吸回最近的整帧。返回 (移动数, 剩余亚帧数)。
    pub fn snap_all_to_frames(&mut self) -> (usize, usize) {
        let moved = self.clip().subframe_count();
        if moved == 0 {
            return (0, 0);
        }
        self.snapshot();
        let clip = &mut self.clips[self.cur];
        let mut hit = 0;
        for c in &mut clip.channels {
            for k in &mut c.keys {
                let r = k.frame.round();
                if (k.frame - r).abs() > 1e-3 {
                    k.frame = r;
                    hit += 1;
                }
            }
        }
        clip.sort_all();
        (hit, clip.subframe_count())
    }

    // ── 剪辑区间 & 裁剪 ────────────────────────────────────────
    pub fn set_in(&mut self) {
        let t = self.time.round().clamp(0.0, self.out_f - 1.0);
        self.in_f = t.min(self.out_f - 1.0).max(0.0);
    }

    pub fn set_out(&mut self) {
        let t = self.time.round().clamp(self.in_f + 1.0, self.len());
        self.out_f = t.max(self.in_f + 1.0).min(self.len());
    }

    pub fn clear_range(&mut self) {
        self.in_f = 0.0;
        self.out_f = self.len();
    }

    /// 裁剪到 [in_f, out_f]：先烘焙变速，再在剪口补关键帧——保证剪口那一帧的姿势跟剪之前完全一样。
    pub fn trim_to_range(&mut self) -> Result<String, String> {
        let l = self.len();
        let a = self.in_f.clamp(0.0, l);
        let b = self.out_f.clamp(0.0, l);
        if b - a < 3.0 {
            return Err("剪辑区间太短（至少 3 帧）：先拖入点 / 出点把区间拉开".into());
        }
        let clip = &self.clips[self.cur];
        let s_in = inv_map(a, &clip.warps, clip.base_len);
        let s_out = inv_map(b, &clip.warps, clip.base_len);

        // 剪之前，剪口两帧的姿势（按通道存）
        let nch = clip.channels.len();
        let mut before_in = vec![0.0f32; nch];
        let mut before_out = vec![0.0f32; nch];
        for ch in 0..nch {
            before_in[ch] = clip.sample(ch, a);
            before_out[ch] = clip.sample(ch, b);
        }
        let name = clip.name;
        let looped = clip.looped;
        let old_tags = clip.pose_tags.clone();

        self.snapshot();
        let clip = &self.clips[self.cur];
        let mut new_channels = Vec::with_capacity(nch);
        for (ch, c) in clip.channels.iter().enumerate() {
            let kind = c.kind;
            let interp = if kind == Kind::Event {
                Interp::Step
            } else {
                Interp::Smooth
            };
            let mut keys: Vec<Key> = Vec::new();
            for k in &c.keys {
                if k.frame > s_in + 1e-3 && k.frame < s_out - 1e-3 {
                    let mut nk = Key::new(k.frame - s_in, k.value, k.interp);
                    nk.out_h = k.out_h;
                    nk.in_h = k.in_h;
                    keys.push(nk);
                }
            }
            // 剪口补帧：起
            keys.push(Key::new(0.0, before_in[ch], interp));
            // 剪口补帧：止
            keys.push(Key::new(s_out - s_in, before_out[ch], interp));
            keys.sort_by(|x, y| x.frame.partial_cmp(&y.frame).unwrap_or(std::cmp::Ordering::Equal));
            new_channels.push(Channel {
                name: c.name,
                kind,
                default: c.default,
                unit: c.unit,
                min: c.min,
                max: c.max,
                keys,
            });
        }
        let mut tags: Vec<(f32, &'static str)> = old_tags
            .iter()
            .filter(|(f, _)| *f >= s_in - 0.5 && *f <= s_out + 0.5)
            .map(|(f, n)| ((*f - s_in).max(0.0), *n))
            .collect();
        tags.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let new_len = s_out - s_in;
        self.clips[self.cur] = Clip {
            name,
            looped,
            base_len: new_len,
            channels: new_channels,
            warps: Vec::new(),
            pose_tags: tags,
        };
        // 验证：剪完以后第 0 帧 / 末帧的姿势和剪之前剪口一样吗
        let after_in = self.clips[self.cur].pose(0.0);
        let after_out = self.clips[self.cur].pose(new_len);
        let mut dmax = 0.0f32;
        for ch in 0..self.clips[self.cur].channels.len() {
            let w = ch_weight(self.clips[self.cur].channels[ch].kind);
            if ch < before_in.len() && ch < after_in.len() {
                dmax = dmax.max((after_in[ch] - before_in[ch]).abs() * w);
                dmax = dmax.max((after_out[ch] - before_out[ch]).abs() * w);
            }
        }
        self.time = 0.0;
        self.in_f = 0.0;
        self.out_f = new_len;
        self.last_cut_delta = Some(dmax);
        let nl = fmt_frames(new_len);
        self.last_cut_desc = Some(format!("{}：F{:.0}–F{:.0} → {} 帧", name, a, b, nl));
        Ok(format!(
            "已裁剪：F{:.0}–F{:.0} → {} 帧 · 剪口补帧，姿势 Δ {:.4}（{}）",
            a,
            b,
            nl,
            dmax,
            if dmax < 0.01 { "保持" } else { "有偏差" }
        ))
    }

    // ── 无损变速 ──────────────────────────────────────────────
    /// 把当前 [in_f, out_f] 区间按 factor 变速（>1 更快，<1 更慢）。
    /// 做法：把区间换算成源帧区间，叠一段 Warp；关键帧的姿势值一个都不动。
    pub fn apply_speed(&mut self, factor: f32) -> Result<String, String> {
        let a = self.in_f;
        let b = self.out_f.min(self.len());
        if b - a < 2.0 {
            return Err("剪辑区间太短：先把入点 / 出点拉开（或点「清除区间」选整段）".into());
        }
        let (b0, b1) = {
            let clip = &self.clips[self.cur];
            (
                inv_map(a, &clip.warps, clip.base_len),
                inv_map(b, &clip.warps, clip.base_len),
            )
        };
        let before = self.clip().total_keys();
        self.snapshot();
        let clip = &mut self.clips[self.cur];
        // 同一区间再变速 = 调这一段，不叠罗汉：先把重叠的旧段去掉
        clip.warps
            .retain(|w| !(w.to > b0 + 1e-3 && w.from < b1 - 1e-3));
        clip.warps.push(Warp {
            from: b0,
            to: b1,
            factor,
        });
        let new_out = map_frame(b1, &clip.warps);
        self.out_f = new_out.min(self.len());
        self.time = self.time.clamp(0.0, self.len());
        let _ = before;
        Ok(format!(
            "F{:.0}–F{:.0} 变速 {:.2}× · 关键帧 {} 个姿势值 0 改动（无损，可逐段撤掉）",
            a, new_out, factor, before
        ))
    }

    pub fn remove_warp(&mut self, idx: usize) -> String {
        if idx >= self.clip().warps.len() {
            return String::new();
        }
        self.snapshot();
        let clip = &mut self.clips[self.cur];
        let w = clip.warps.remove(idx);
        let l = clip.len_out();
        self.out_f = self.out_f.min(l).max(1.0);
        self.in_f = self.in_f.min(self.out_f);
        self.time = self.time.min(l);
        format!("已撤掉 F{:.0}–F{:.0} 的 {:.2}× 变速", w.from, w.to, w.factor)
    }

    pub fn clear_warps(&mut self) -> String {
        if self.clip().warps.is_empty() {
            return "当前没有变速段".into();
        }
        self.snapshot();
        self.clips[self.cur].warps.clear();
        self.clamp_view();
        "已清除全部变速（恢复原始节奏）".into()
    }

    // ── 一致性 ────────────────────────────────────────────────
    pub fn pose_delta(&self, clip_a: usize, ta: f32, clip_b: usize, tb: f32) -> f32 {
        let a = &self.clips[clip_a];
        let b = &self.clips[clip_b];
        let mut d = 0.0f32;
        let n = a.channels.len().min(b.channels.len());
        for ch in 0..n {
            let w = ch_weight(a.channels[ch].kind);
            d = d.max((a.sample(ch, ta) - b.sample(ch, tb)).abs() * w);
        }
        d
    }

    /// 剪辑序列里每处衔接的状态：(Δ, 是否一致)
    pub fn junctions(&self) -> Vec<(f32, bool)> {
        let mut out = Vec::new();
        for i in 0..self.seq.len().saturating_sub(1) {
            let a = self.seq[i];
            let b = self.seq[i + 1];
            let d = self.pose_delta(a, self.clips[a].len_out(), b, 0.0);
            out.push((d, d <= POSE_OK));
        }
        out
    }

    /// 把片段 B 的第 0 帧姿势对齐到给定姿势（缺失的通道在第 0 帧补关键帧）。
    fn stamp_pose_at_zero(clip: &mut Clip, pose: &[f32]) -> usize {
        let mut fixed = 0;
        for ch in 0..clip.channels.len().min(pose.len()) {
            let kind = clip.channels[ch].kind;
            let w = ch_weight(kind);
            let cur = clip.sample_src(ch, 0.0);
            if (cur - pose[ch]).abs() * w <= 0.03 {
                continue;
            }
            let interp = if kind == Kind::Event {
                Interp::Step
            } else {
                Interp::Smooth
            };
            if let Some(k) = clip.channels[ch]
                .keys
                .iter_mut()
                .find(|k| k.frame.abs() < 1e-3)
            {
                k.value = pose[ch];
            } else {
                clip.channels[ch].keys.push(Key::new(0.0, pose[ch], interp));
            }
            clip.sort_all();
            fixed += 1;
        }
        fixed
    }

    pub fn align_junction(&mut self, j: usize) -> String {
        if j + 1 >= self.seq.len() {
            return String::new();
        }
        let a = self.seq[j];
        let b = self.seq[j + 1];
        let pose = self.clips[a].pose(self.clips[a].len_out());
        self.snapshot();
        let fixed = Self::stamp_pose_at_zero(&mut self.clips[b], &pose);
        let d = self.pose_delta(a, self.clips[a].len_out(), b, 0.0);
        format!(
            "衔接已对齐：{} → {} 的第 0 帧补/改了 {} 个通道，Δ {:.3}",
            self.clips[a].name, self.clips[b].name, fixed, d
        )
    }

    pub fn align_all_junctions(&mut self) -> String {
        let bad: Vec<usize> = self
            .junctions()
            .iter()
            .enumerate()
            .filter(|(_, (_, ok))| !*ok)
            .map(|(i, _)| i)
            .collect();
        if bad.is_empty() {
            return "所有衔接姿势都一致，无需对齐".into();
        }
        self.snapshot();
        let mut channels_fixed = 0;
        for &j in &bad {
            let a = self.seq[j];
            let b = self.seq[j + 1];
            let pose = self.clips[a].pose(self.clips[a].len_out());
            channels_fixed += Self::stamp_pose_at_zero(&mut self.clips[b], &pose);
        }
        format!(
            "已对齐 {} 处衔接（{} 个通道补/改第 0 帧），现在全部一致",
            bad.len(),
            channels_fixed
        )
    }

    pub fn fix_loop_seam(&mut self) -> Result<String, String> {
        let cur = self.cur;
        let clip = &self.clips[cur];
        if !clip.looped {
            return Err("当前动作不是循环动作，没有循环接缝".into());
        }
        let len = clip.base_len;
        let d = self.pose_delta(cur, clip.len_out(), cur, 0.0);
        if d <= POSE_OK {
            return Ok(format!("循环接缝本来就一致（Δ {:.3}）", d));
        }
        let pose0 = clip.pose(0.0);
        self.snapshot();
        let clip = &mut self.clips[cur];
        let mut fixed = 0;
        for ch in 0..clip.channels.len() {
            let kind = clip.channels[ch].kind;
            let w = ch_weight(kind);
            let last = clip.sample_src(ch, len);
            if (last - pose0[ch]).abs() * w <= 0.03 {
                continue;
            }
            let interp = if kind == Kind::Event {
                Interp::Step
            } else {
                Interp::Smooth
            };
            if let Some(k) = clip.channels[ch]
                .keys
                .iter_mut()
                .find(|k| (k.frame - len).abs() < 1e-3)
            {
                k.value = pose0[ch];
            } else {
                clip.channels[ch].keys.push(Key::new(len, pose0[ch], interp));
            }
            clip.sort_all();
            fixed += 1;
        }
        Ok(format!("循环接缝已对齐：末帧贴首帧，改了 {} 个通道", fixed))
    }

    // ── 剪辑序列 ──────────────────────────────────────────────
    pub fn append_seq(&mut self, clip_idx: usize) -> String {
        self.snapshot();
        self.seq.push(clip_idx);
        self.seq_sel = Some(self.seq.len() - 1);
        format!("剪辑序列追加「{}」", self.clips[clip_idx].name)
    }

    pub fn remove_seq(&mut self, i: usize) -> String {
        if self.seq.len() <= 1 || i >= self.seq.len() {
            return "序列至少保留 1 个片段".into();
        }
        let name = self.clips[self.seq[i]].name;
        self.snapshot();
        self.seq.remove(i);
        self.seq_sel = match self.seq_sel {
            Some(s) if s == i => None,
            Some(s) if s > i => Some(s - 1),
            other => other,
        }
        .filter(|&s| s < self.seq.len());
        format!("已从序列移除「{}」", name)
    }

    /// 把序列里的第 `from` 段拖到第 `to` 个位置（0 起始，插入后它落在 `to`）。可撤销。
    pub fn move_seq(&mut self, from: usize, to: usize) -> String {
        let n = self.seq.len();
        if from >= n || to >= n || from == to {
            return String::new();
        }
        let name = self.clips[self.seq[from]].name;
        self.snapshot();
        let v = self.seq.remove(from);
        self.seq.insert(to, v);
        self.seq_sel = Some(to);
        format!("剪辑序列：「{}」移到第 {} 位（共 {} 段 · Ctrl+Z 可撤销）", name, to + 1, n)
    }

    /// 一致性检查清单（左栏「动作一致性检查」卡片直接展示）。
    pub fn checks(&self) -> Vec<Check> {
        let clip = self.clip();
        let mut out = Vec::new();

        // 1 · 子帧体检
        let sub = clip.subframe_count();
        out.push(Check {
            ok: sub == 0,
            title: "卡帧".into(),
            detail: if sub == 0 {
                "全部在整帧上".into()
            } else {
                format!("{} 个亚帧关键帧", sub)
            },
            fix: if sub > 0 { Fix::Snap } else { Fix::None },
        });

        // 2 · 循环接缝
        if clip.looped {
            let d = self.pose_delta(self.cur, clip.len_out(), self.cur, 0.0);
            out.push(Check {
                ok: d <= POSE_OK,
                title: "循环接缝".into(),
                detail: format!("首尾姿势 Δ {:.2}", d),
                fix: if d > POSE_OK { Fix::LoopSeam } else { Fix::None },
            });
        } else {
            out.push(Check {
                ok: true,
                title: "循环接缝".into(),
                detail: "非循环动作".into(),
                fix: Fix::None,
            });
        }

        // 3 · 剪辑衔接
        let js = self.junctions();
        let bad = js.iter().filter(|(_, ok)| !ok).count();
        out.push(Check {
            ok: bad == 0,
            title: "剪辑衔接".into(),
            detail: if js.is_empty() {
                "序列里只有 1 个片段".into()
            } else if bad == 0 {
                format!("{} 处衔接一致", js.len())
            } else {
                format!("{}/{} 处不一致（会跳）", bad, js.len())
            },
            fix: if bad > 0 { Fix::AlignAll } else { Fix::None },
        });

        // 4 · 变速守恒
        let nw = clip.warps.len();
        out.push(Check {
            ok: true,
            title: "无损变速".into(),
            detail: if nw == 0 {
                "未变速".into()
            } else {
                format!("{} 段 · 姿势值 0 改动", nw)
            },
            fix: Fix::None,
        });

        // 5 · 剪口姿势
        out.push(match self.last_cut_delta {
            Some(d) => Check {
                ok: d < 0.01,
                title: "剪口姿势".into(),
                detail: if d < 0.01 {
                    format!("已裁剪 · 保持 Δ {:.4}", d)
                } else {
                    format!("已裁剪 · 偏差 Δ {:.4}", d)
                },
                fix: Fix::None,
            },
            None => Check {
                ok: true,
                title: "剪口姿势".into(),
                detail: "未裁剪 · 裁剪时自动补帧".into(),
                fix: Fix::None,
            },
        });

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cubic_val(av: f32, bv: f32, dy_out: f32, dy_in: f32, t: f32) -> f32 {
        let keys = vec![
            {
                let mut k = Key::new(0.0, av, Interp::Smooth);
                k.out_h[1] = dy_out;
                k
            },
            {
                let mut k = Key::new(10.0, bv, Interp::Smooth);
                k.in_h[1] = dy_in;
                k
            },
        ];
        sample_keys(&keys, t * 10.0, av)
    }

    #[test]
    fn bezier_default_equals_smoothstep() {
        // 默认手柄 (1/3, 0)：P1/P2 的 y 等于两键值。x1=1/3、x2=2/3 时 x(s)=s，
        // 值空间三次多项式退化成 3s²−2s³ = 经典 smoothstep。
        for i in 0..=20 {
            let t = i as f32 / 20.0;
            let s = bezier_solve_s(t, HANDLE_DEFAULT[0], 1.0 - HANDLE_DEFAULT[0]);
            assert!((s - t).abs() < 1e-3, "t={} s={}", t, s);
            let u = 1.0 - s;
            let got = 3.0 * u * s * s + s * s * s; // av=0, bv=1, c1=0, c2=1
            let want = t * t * (3.0 - 2.0 * t);
            assert!((got - want).abs() < 1e-3, "t={} got={} want={}", t, got, want);
        }
        // 默认手柄走 sample_keys 的快路径，结果也是 smoothstep
        let got = cubic_val(0.0, 10.0, 0.0, 0.0, 0.3);
        assert!((got - 10.0 * 0.3 * 0.3 * (3.0 - 0.6)).abs() < 1e-4, "got={}", got);
    }

    #[test]
    fn value_space_handles_change_curve_shape() {
        // 出手柄往上抬 10（= 整段 Δ值）→ 前段更快到值 → 中点高于默认 5.0
        let steep = cubic_val(0.0, 10.0, 10.0, 0.0, 0.5);
        assert!(steep > 6.0, "steep={}", steep);
        // 入手柄往下压 5（P2 = 末键值 + 5 = 15）→ 后段冲高回弹，中点仍高于线性
        let back = cubic_val(0.0, 10.0, 0.0, -5.0, 0.5);
        assert!(back > 5.0, "back={}", back);
        // 端点值不受手柄影响
        assert!((cubic_val(0.0, 10.0, 8.0, -8.0, 0.0) - 0.0).abs() < 1e-4);
        assert!((cubic_val(0.0, 10.0, 8.0, -8.0, 1.0) - 10.0).abs() < 1e-4);
    }

    #[test]
    fn flat_segment_handle_still_bends() {
        // 第八轮 D：相邻两键值相等（dv = 0）时，旧的归一化写法除以 0 失效；值空间写法照样能拉出弧
        let flat_mid = cubic_val(5.0, 5.0, 0.0, 0.0, 0.5);
        assert!((flat_mid - 5.0).abs() < 1e-4, "default flat={}", flat_mid);
        let up = cubic_val(5.0, 5.0, 4.0, 0.0, 0.5);
        assert!(up > 5.5, "up={}", up);
        let down = cubic_val(5.0, 5.0, -4.0, 0.0, 0.5);
        assert!(down < 4.5, "down={}", down);
        // 两端仍然精确回到键值
        assert!((cubic_val(5.0, 5.0, 4.0, 0.0, 0.0) - 5.0).abs() < 1e-4);
        assert!((cubic_val(5.0, 5.0, 4.0, 0.0, 1.0) - 5.0).abs() < 1e-4);
    }

    #[test]
    fn sample_uses_custom_handles_only_for_smooth() {
        let mut keys = vec![
            Key::new(0.0, 0.0, Interp::Smooth),
            Key::new(10.0, 10.0, Interp::Linear),
        ];
        let mid_default = sample_keys(&keys, 5.0, 0.0);
        assert!((mid_default - 5.0).abs() < 1e-4);
        keys[0].out_h = [0.333, 10.0];
        let mid_custom = sample_keys(&keys, 5.0, 0.0);
        assert!(mid_custom > 6.0, "mid_custom={}", mid_custom);
        // 线性段忽略手柄（段缓动看起点的 interp）
        keys[0].interp = Interp::Linear;
        keys[0].out_h = [0.333, 10.0];
        assert!((sample_keys(&keys, 5.0, 0.0) - 5.0).abs() < 1e-4);
        // 阶梯段同理
        keys[0].interp = Interp::Step;
        assert!((sample_keys(&keys, 5.0, 0.0) - 0.0).abs() < 1e-4);
    }

    #[test]
    fn zoom_range_fits_selection_and_clamps() {
        let mut s = AnimState::new();
        let l = s.len();
        s.tl_zoom_range(l * 0.25, l * 0.5);
        assert!((s.tl_zoom - 4.0).abs() < 0.05, "z={}", s.tl_zoom);
        assert!((s.tl_scroll - l * 0.25).abs() < 0.05, "s={}", s.tl_scroll);
        // 选得极窄 → 封顶 TL_ZOOM_MAX，并围绕选区中心
        let c = l * 0.75;
        s.tl_zoom_range(c - 0.01, c + 0.01);
        assert!((s.tl_zoom - TL_ZOOM_MAX).abs() < 1e-3);
        assert!((s.tl_span() - l / TL_ZOOM_MAX).abs() < 1e-3);
        let mid = s.tl_scroll + s.tl_span() * 0.5;
        assert!((mid - c).abs() <= s.tl_span() * 0.5 + 0.05, "mid={} c={}", mid, c);
        // 反向拖（b < a）也能用；整个全片区间 → 回到 1×
        s.tl_fit();
        s.tl_zoom_range(l, 0.0);
        assert!((s.tl_zoom - 1.0).abs() < 1e-3);
        assert_eq!(s.tl_scroll, 0.0);
        // 越界夹住不崩
        s.tl_zoom_range(-50.0, l + 50.0);
        assert!((s.tl_zoom - 1.0).abs() < 1e-3);
        s.tl_zoom_range(l + 10.0, l + 20.0);
        assert!(s.tl_scroll <= (l - s.tl_span()).max(0.0) + 1e-4);
    }

    #[test]
    fn select_clip_keeps_zoom_and_clamps() {
        let mut s = AnimState::new();
        let l = s.len();
        s.tl_set_zoom(4.0, l * 0.5);
        let z = s.tl_zoom;
        s.select_clip(CLIP_WINDUP);
        assert!((s.tl_zoom - z).abs() < 1e-3, "zoom reset: {}", s.tl_zoom);
        let span = s.tl_span();
        assert!(s.tl_scroll <= (s.len() - span).max(0.0) + 1e-3);
        // 换到最短的动作：缩放仍保留，平移夹进合法范围
        let shortest = (0..s.clips.len())
            .min_by(|&a, &b| s.clips[a].len_out().partial_cmp(&s.clips[b].len_out()).unwrap())
            .unwrap();
        s.tl_scroll = 9999.0;
        s.select_clip(shortest);
        let span = s.tl_span();
        assert!((s.tl_zoom - z).abs() < 1e-3);
        assert!(s.tl_scroll >= -1e-4 && s.tl_scroll <= (s.len() - span).max(0.0) + 1e-3);
    }

    #[test]
    fn switch_to_custom_keeps_builtin_untouched_and_exposes_add_remove() {
        use crate::skeleton::RigId;
        let mut st = AnimState::new();
        let h_bones = st.skeleton().bones.len();
        let h_ch = st.clips[0].channels.len();
        let msg = st.switch_to_custom();
        assert!(msg.contains("已复制"), "{msg}");
        assert_eq!(st.rig, RigId::Custom);
        assert!(st.is_custom());
        assert_eq!(st.skeleton().bones.len(), h_bones);
        assert_eq!(st.clips[0].channels.len(), h_ch);
        // 加一根骨：骨架 / 每个动作 / curve_pins 都多一列
        let m = st.add_bone(7);
        assert!(m.contains("已加骨"), "{m}");
        assert_eq!(st.skeleton().bones.len(), h_bones + 1);
        assert_eq!(st.skeleton().defs.len(), h_ch + 1);
        for cl in &st.clips {
            assert_eq!(cl.channels.len(), h_ch + 1);
        }
        assert_eq!(st.curve_pins.len(), h_ch + 1);
        assert_eq!(st.active_channel, Some(h_ch));
        // 每一帧都能按新骨架求值（新通道没有关键帧 → 取默认值 0）
        let sp = crate::skeleton::eval(st.skeleton(), &st.clip().pose(10.0));
        assert_eq!(sp.bones.len(), h_bones + 1);
        // 撤销 → 回到 20 骨 / 25 通道；重做 → 又回来（快照里带骨架）
        assert!(st.undo());
        assert_eq!(st.skeleton().bones.len(), h_bones);
        assert_eq!(st.clips[0].channels.len(), h_ch);
        assert_eq!(st.curve_pins.len(), h_ch);
        assert!(st.redo());
        assert_eq!(st.skeleton().bones.len(), h_bones + 1);
        assert_eq!(st.clips[0].channels.len(), h_ch + 1);
        // 切回内置模板：内置骨架原封不动、还是 25 通道；再切回自定义：刚才加的第 21 根骨还在
        let m2 = st.switch_rig(RigId::Humanoid);
        assert!(m2.contains("人形剑士"), "{m2}");
        assert_eq!(st.skeleton().bones.len(), h_bones);
        assert_eq!(st.clips[0].channels.len(), h_ch);
        let m3 = st.switch_to_custom();
        assert!(m3.contains("切回"), "{m3}");
        assert_eq!(st.skeleton().bones.len(), h_bones + 1);
        assert_eq!(st.clips[0].channels.len(), h_ch + 1);
        // 内置模板依然只读
        assert!(st.remove_bone(0).contains("根骨"));
    }

    #[test]
    fn remove_bone_in_custom_rig_syncs_clips_and_pins() {
        use crate::skeleton::RigId;
        let mut st = AnimState::new();
        st.switch_to_custom();
        let (bi, ch) = {
            let c = st.custom.as_mut().unwrap();
            c.skel.push_child_bone(7).unwrap()
        };
        for cl in &mut st.clips {
            cl.channels.push(Channel {
                name: st.custom.as_ref().unwrap().skel.defs[ch].0,
                kind: Kind::Rot,
                default: 0.0,
                unit: "°",
                min: -180.0,
                max: 180.0,
                keys: vec![],
            });
        }
        st.curve_pins.resize(ch + 1, false);
        st.curve_pins[ch] = true;
        st.active_channel = Some(ch);
        let nb = st.skeleton().bones.len();
        let nd = st.skeleton().defs.len();
        let msg = st.remove_bone(bi);
        assert!(msg.contains("已删骨"), "{msg}");
        assert_eq!(st.skeleton().bones.len(), nb - 1);
        assert!(st.skeleton().defs.len() < nd);
        for cl in &st.clips {
            assert_eq!(cl.channels.len(), st.skeleton().defs.len());
        }
        assert_eq!(st.curve_pins.len(), st.skeleton().defs.len());
        // 选中通道被删 → 清空，不会指向不存在的通道
        assert!(st.active_channel.is_none() || st.active_channel.unwrap() < st.skeleton().defs.len());
        assert!(st.undo());
        assert_eq!(st.skeleton().bones.len(), nb);
        assert_eq!(st.curve_pins.len(), st.clips[0].channels.len());
        let _ = RigId::Custom;
    }
}
