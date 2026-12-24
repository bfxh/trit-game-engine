//! 特效渲染（对标 UE Niagara 的思路重写）：
//! - 程序化贴图：soft glow / 4 张 fbm 烟团 / comet streak / 4 芒星耀斑（不依赖外部 PNG）
//! - 批量精灵：同一层内所有粒子合并成一张 Mesh（每层 1 个 draw call），按深度排序
//! - 发射器分层：每个特效是「背景 → 地面法阵/焦痕 → 舞台主体 → 主发射器 → 子发射器（火星/烟/碎片）→ 前景」的配方
//! - 渲染器：Sprite（发光 / 烟团 / 拖尾）、Ribbon（光带）、Beam（分形闪电）、Decal（透视法阵）
//! - 参数依然由右侧滑块驱动：速率 / 寿命 / 半径 / 速度 / 大小 / 数量 / 亮度 / 噪声 / 湍流 / 重力 / 拖尾

use eframe::egui::{
    self, Color32, ColorImage, Context, Id, Mesh, Painter, Pos2, Rect, Shape, Stroke,
    TextureHandle, TextureOptions, Vec2, pos2, vec2,
};
use eframe::egui::epaint::{Vertex, WHITE_UV};
use editor_core::project::TexSheetCfg;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VfxParams {
    /// 主色（RGB）。各配方的全部色阶都从它派生，改主色即整体换色。
    pub color: [u8; 3],
    /// 色相偏移（度，-180..180）：绕色环整体旋转。
    pub hue: f32,
    /// 饱和度倍率（0..2，1 为原样）：0 去色，>1 更浓并略提亮。
    pub sat: f32,
    /// 冷暖（-1 偏冷蓝 .. 0 原样 .. +1 偏暖金）。
    pub warm: f32,
    /// 在地面上的位置偏移（米）：X 向右、Z 向远处；0, 0 = 舞台中央。
    pub ox: f32,
    pub oz: f32,
    /// 整体缩放倍率（0.25..4，1 = 原大小）。
    pub scale: f32,
    /// 在地面平面上的旋转角度（度，-180..180，0 = 原朝向）——视口拖顶部圆点 / 右栏可改。
    pub rot: f32,
    /// 材质混合：0 加色（默认）· 1 滤色 · 2 叠加 · 3 正常。
    pub blend: u8,
    /// 高光色（RGB）：把配方里的白热 / 高光色阶往它偏。
    pub hi: [u8; 3],
    /// 高光强度（0..=1）：0 = 配方默认白热，1 = 高光完全用 `hi`。
    pub hi_amt: f32,
    /// 0 火焰 · 1 雷电 · 2 爆炸 · 3 烟雾 · 4 雨雪 · 5 魔法阵 · 6 治疗光环 · 7 暗影冲击
    pub kind: usize,
    /// 启用哪些分层：bit i 对应 `layers_of(kind)[i]`；`all_layers(kind)` 为全开。
    pub layers: u32,
    /// 合成片段的整体亮度系数（0..=1）：时间线在片段头尾做淡入淡出，单特效预览恒为 1。
    pub gain_mul: f32,
    /// 特效总时长（秒）：爆发型特效按 t / dur 推进时间轴。
    pub dur: f32,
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
    /// 第 53 轮 · 地面互动动效：0 关 · 1 光波（按压发亮向外扩散）· 2 地裂 · 3 光波 + 地裂。
    pub floor_fx: u8,
    /// 地面动效相对片段起点的延迟（秒，0..=3）。
    pub floor_delay: f32,
    /// 地面动效扩散半径（米，0.6..=6.0）。
    pub floor_radius: f32,
    /// 地面动效强度倍率（0.2..=2.0）。
    pub floor_power: f32,
    /// 第 54 轮 · 地面动效颜色：`[0, 0, 0]` = 自动跟随主色；非零 = 地面专用色（外部特效默认取贴图主色，仍受色相 / 饱和 / 冷暖调色）。
    pub floor_tint: [u8; 3],
    /// 第 67 轮 · 内容拆分：只显示材质 / 序列帧的哪个子矩形 `[u0, v0, u1, v1]`（0..1，默认 `[0,0,1,1]` 整张）。
    /// 左右对半 = `[0,0,0.5,1]` / `[0.5,0,1,1]`，上下对半 = `[0,0,1,0.5]` / `[0,0.5,1,1]`。
    pub uv_crop: [f32; 4],
}

/// 整张材质（不裁切）。
pub const UV_CROP_FULL: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// 夹紧内容裁切矩形到 0..1，并保证 u0<u1 / v0<v1；非法值回整张。
pub fn clamp_uv_crop(c: [f32; 4]) -> [f32; 4] {
    let f = |v: f32, fb: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { fb };
    let mut u0 = f(c[0], 0.0);
    let mut v0 = f(c[1], 0.0);
    let mut u1 = f(c[2], 1.0);
    let mut v1 = f(c[3], 1.0);
    if u1 < u0 { std::mem::swap(&mut u0, &mut u1); }
    if v1 < v0 { std::mem::swap(&mut v0, &mut v1); }
    if u1 - u0 < 0.02 { u0 = 0.0; u1 = 1.0; }
    if v1 - v0 < 0.02 { v0 = 0.0; v1 = 1.0; }
    [u0, v0, u1, v1]
}

/// 把裁切矩形套到纹理 UV 上（支持单帧 UV / 图集单元）。
pub fn apply_uv_crop(uv: [f32; 4], crop: [f32; 4]) -> [f32; 4] {
    let c = clamp_uv_crop(crop);
    let du = uv[2] - uv[0];
    let dv = uv[3] - uv[1];
    [
        uv[0] + du * c[0],
        uv[1] + dv * c[1],
        uv[0] + du * c[2],
        uv[1] + dv * c[3],
    ]
}

/// 内容裁切是否还是整张。
pub fn uv_crop_is_full(c: [f32; 4]) -> bool {
    let c = clamp_uv_crop(c);
    c[0] <= 1e-4 && c[1] <= 1e-4 && c[2] >= 0.9999 && c[3] >= 0.9999
}

/// 地面动效界面用模式名（`vfx.rs` 按 `floor_fx & 3` 下标取）。
pub const FLOOR_FX_NAMES: [&str; 4] = ["关", "光波", "地裂", "光波 + 地裂"];
/// 地面动效默认半径（米）。
pub const DEFAULT_FLOOR_RADIUS: f32 = 2.4;

pub fn clamp_floor_fx(v: u8) -> u8 { v & 3 }
pub fn clamp_floor_delay(v: f32) -> f32 { if v.is_finite() { v.clamp(0.0, 3.0) } else { 0.0 } }
pub fn clamp_floor_radius(v: f32) -> f32 { if v.is_finite() { v.clamp(0.6, 6.0) } else { DEFAULT_FLOOR_RADIUS } }
pub fn clamp_floor_power(v: f32) -> f32 { if v.is_finite() { v.clamp(0.2, 2.0) } else { 1.0 } }
/// 特效朝向（度）：归一到 (-180, 180]。
pub fn clamp_rot(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    let mut r = v % 360.0;
    if r > 180.0 { r -= 360.0; }
    if r <= -180.0 { r += 360.0; }
    r
}

impl VfxParams {
    /// 稳态同时存活的粒子数：发射率 × 生命周期，再受总数上限约束（1..=320）。
    pub fn live_count(&self) -> usize {
        let life = self.lifetime.clamp(0.05, 10.0);
        let n = (self.rate.max(0.0) * life).round() as usize;
        let cap = self.count.max(0.0) as usize;
        n.min(cap).clamp(1, 320)
    }

    /// 第 i 个分层是否启用。
    pub fn has_layer(&self, i: usize) -> bool {
        self.layers & (1u32 << i) != 0
    }

    /// 调色后的主色：主色 → 色相旋转 → 饱和度缩放 → 冷暖混合。
    /// 每个配方开头都用它替代原始主色，所以调色作用到整个配方的所有色阶。
    pub fn graded(&self) -> [u8; 3] {
        grade_color(self.color, self.hue, self.sat, self.warm)
    }

    /// 高光色：把配方默认高光 `hot` 往 `self.hi` 偏 `self.hi_amt`。强度 0 时原样返回。
    pub fn hi_color(&self, hot: [u8; 3]) -> [u8; 3] {
        let amt = if self.hi_amt.is_finite() {
            self.hi_amt.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if amt <= 1e-4 {
            return hot;
        }
        mix3(hot, self.hi, amt)
    }

    /// 第 54 轮 · 地面动效的颜色：
    /// - 原生特效：跟随调色后的主色；
    /// - 外部特效：主色仍是默认白时用贴图主色（`floor_tint`），改过主色则跟随主色；
    /// - 贴图主色偏灰时略提饱和 / 明度，保证地面光波和裂纹热芯够亮。
    pub fn floor_color(&self) -> [u8; 3] {
        let main = self.graded();
        if self.floor_tint == [0, 0, 0] {
            return main;
        }
        if self.kind >= 8 && self.color != [255, 255, 255] {
            return main;
        }
        let tint = grade_color(self.floor_tint, self.hue, self.sat, self.warm);
        let (h, s, v) = rgb_to_hsv(tint);
        if s < 0.04 {
            return tint;
        }
        hsv_to_rgb(h, (s * 1.3).clamp(0.45, 0.90), v.max(0.92))
    }
}

/// 材质混合的名称表（与 `VfxParams::blend` 的 0..4 一一对应）。
pub const BLEND_NAMES: [&str; 4] = ["加色", "滤色", "叠加", "正常"];

/// 默认高光色（与 `VfxParamsDoc::default().hi` 一致）。
pub const DEFAULT_HI: [u8; 3] = [255, 250, 235];

/// RGB → HSV（H：0..360 度，S / V：0..1）。
pub fn rgb_to_hsv(rgb: [u8; 3]) -> (f32, f32, f32) {
    let r = rgb[0] as f32 / 255.0;
    let g = rgb[1] as f32 / 255.0;
    let b = rgb[2] as f32 / 255.0;
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let d = mx - mn;
    let mut h = if d < 1e-6 {
        0.0
    } else if (mx - r).abs() < 1e-6 {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if (mx - g).abs() < 1e-6 {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    if h < 0.0 {
        h += 360.0;
    }
    let s = if mx <= 1e-6 { 0.0 } else { d / mx };
    (h, s, mx)
}

/// HSV → RGB（H：度，S / V：0..1）。
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match (hp.floor() as i32).clamp(0, 5) {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// 统一调色：色相旋转（度）+ 饱和度倍率 + 冷暖染色。参数为 0 / 1 / 0 时原样返回。
pub fn grade_color(rgb: [u8; 3], hue_deg: f32, sat: f32, warm: f32) -> [u8; 3] {
    let hue_deg = if hue_deg.is_finite() { hue_deg } else { 0.0 };
    let sat = if sat.is_finite() { sat.clamp(0.0, 2.0) } else { 1.0 };
    let warm = if warm.is_finite() { warm.clamp(-1.0, 1.0) } else { 0.0 };
    let (h, s, v) = rgb_to_hsv(rgb);
    let s2 = if sat <= 1.0 {
        s * sat
    } else {
        s + (1.0 - s) * (sat - 1.0)
    };
    let v2 = (v * (1.0 + 0.20 * (sat - 1.0).max(0.0))).clamp(0.0, 1.0);
    let base = hsv_to_rgb(h + hue_deg, s2, v2);
    if warm > 0.0 {
        mix3(base, [255, 178, 96], warm * 0.55)
    } else if warm < 0.0 {
        mix3(base, [96, 158, 255], -warm * 0.55)
    } else {
        base
    }
}

/// 合成时间线的三条轨道（组件按轨道落位）。
pub const TRACK_NAMES: [&str; 3] = ["光效", "粒子", "法阵"];

/// 一个可拆分的特效组件（层）：规范原名 + 中 / 英显示名 + 所属轨道（`TRACK_NAMES` 下标）。
#[derive(Clone, Copy, Debug)]
pub struct LayerDef {
    /// 规范原名（库内稳定标识，落盘与自定义分类按它走，不随语言变化）。
    pub name: &'static str,
    /// 纯中文显示名。
    pub zh: &'static str,
    /// 纯英文显示名。
    pub en: &'static str,
    pub track: u8,
}

impl LayerDef {
    /// 按语言取显示名：`en = true` 取英文名，否则取中文名。
    pub fn display(&self, en: bool) -> &'static str {
        if en {
            self.en
        } else {
            self.zh
        }
    }
}

const L_FIRE: [LayerDef; 8] = [
    LayerDef { name: "烟柱", zh: "烟柱", en: "Smoke Column", track: 1 },
    LayerDef { name: "地面光晕", zh: "地面光晕", en: "Ground Halo", track: 0 },
    LayerDef { name: "体积火团", zh: "体积火团", en: "Volumetric Fireball", track: 0 },
    LayerDef { name: "白热内核", zh: "白热内核", en: "White-Hot Core", track: 0 },
    LayerDef { name: "火舌拖尾", zh: "火舌拖尾", en: "Flame Tongue Trail", track: 1 },
    LayerDef { name: "火星余烬", zh: "火星余烬", en: "Ember Sparks", track: 1 },
    LayerDef { name: "根部火光", zh: "根部火光", en: "Root Glow", track: 0 },
    LayerDef { name: "地面火环", zh: "地面火环", en: "Ground Fire Ring", track: 2 },
];
const L_LIGHTNING: [LayerDef; 9] = [
    LayerDef { name: "风暴云层", zh: "风暴云层", en: "Storm Cloud Layer", track: 1 },
    LayerDef { name: "云层电光", zh: "云层电光", en: "Cloud Lightning", track: 0 },
    LayerDef { name: "落雷主干", zh: "落雷主干", en: "Lightning Main Bolt", track: 0 },
    LayerDef { name: "闪电分支", zh: "闪电分支", en: "Lightning Branches", track: 0 },
    LayerDef { name: "落点闪光", zh: "落点闪光", en: "Impact Flash", track: 0 },
    LayerDef { name: "落点光环", zh: "落点光环", en: "Impact Halo", track: 2 },
    LayerDef { name: "落点电火花", zh: "落点电火花", en: "Impact Sparks", track: 1 },
    LayerDef { name: "绕身电弧", zh: "绕身电弧", en: "Body Arcs", track: 0 },
    LayerDef { name: "漂浮电光尘", zh: "漂浮电光尘", en: "Floating Electric Dust", track: 1 },
];
const L_EXPLOSION: [LayerDef; 10] = [
    LayerDef { name: "地面火光", zh: "地面火光", en: "Ground Firelight", track: 0 },
    LayerDef { name: "地面冲击环", zh: "地面冲击环", en: "Ground Shock Ring", track: 2 },
    LayerDef { name: "地面裂纹", zh: "地面裂纹", en: "Ground Crack", track: 2 },
    LayerDef { name: "后层烟团", zh: "后层烟团", en: "Back Smoke Puff", track: 1 },
    LayerDef { name: "火球", zh: "火球", en: "Fireball", track: 0 },
    LayerDef { name: "前层暗烟", zh: "前层暗烟", en: "Front Dark Smoke", track: 1 },
    LayerDef { name: "飞溅火花", zh: "飞溅火花", en: "Splash Sparks", track: 1 },
    LayerDef { name: "余烬", zh: "余烬", en: "Embers", track: 1 },
    LayerDef { name: "闪光核心", zh: "闪光核心", en: "Flash Core", track: 0 },
    LayerDef { name: "屏幕冲击环", zh: "屏幕冲击环", en: "Screen Shock Ring", track: 0 },
];
const L_SMOKE: [LayerDef; 6] = [
    LayerDef { name: "体积光柱", zh: "体积光柱", en: "Volumetric Light Pillar", track: 0 },
    LayerDef { name: "烟雾主体", zh: "烟雾主体", en: "Main Smoke Body", track: 1 },
    LayerDef { name: "地面氛围光", zh: "地面氛围光", en: "Ground Ambient Glow", track: 0 },
    LayerDef { name: "前景亮烟", zh: "前景亮烟", en: "Foreground Bright Smoke", track: 1 },
    LayerDef { name: "浮尘", zh: "浮尘", en: "Floating Dust", track: 1 },
    LayerDef { name: "体积补光", zh: "体积补光", en: "Volumetric Fill Light", track: 0 },
];
const L_SNOW: [LayerDef; 7] = [
    LayerDef { name: "天光与反光", zh: "天光与反光", en: "Sky Light and Reflection", track: 0 },
    LayerDef { name: "低雾", zh: "低雾", en: "Low Fog", track: 1 },
    LayerDef { name: "斜雨丝", zh: "斜雨丝", en: "Slanting Rain Streaks", track: 1 },
    LayerDef { name: "雪花", zh: "雪花", en: "Snowflakes", track: 1 },
    LayerDef { name: "前景虚焦雪片", zh: "前景虚焦雪片", en: "Foreground Bokeh Snowflakes", track: 1 },
    LayerDef { name: "地面涟漪", zh: "地面涟漪", en: "Ground Ripples", track: 2 },
    LayerDef { name: "冰晶闪点", zh: "冰晶闪点", en: "Ice Crystal Sparkles", track: 1 },
];
const L_MAGIC: [LayerDef; 10] = [
    LayerDef { name: "地面光晕", zh: "地面光晕", en: "Ground Halo", track: 0 },
    LayerDef { name: "外圈双环与刻度", zh: "外圈双环与刻度", en: "Outer Twin Rings and Ticks", track: 2 },
    LayerDef { name: "符文圈", zh: "符文圈", en: "Rune Ring", track: 2 },
    LayerDef { name: "中圈", zh: "中圈", en: "Middle Ring", track: 2 },
    LayerDef { name: "八芒星", zh: "八芒星", en: "Eight-Pointed Star", track: 2 },
    LayerDef { name: "内层法印", zh: "内层法印", en: "Inner Sigil", track: 2 },
    LayerDef { name: "中心光柱", zh: "中心光柱", en: "Center Light Pillar", track: 0 },
    LayerDef { name: "上升光尘", zh: "上升光尘", en: "Rising Light Dust", track: 1 },
    LayerDef { name: "绕身光带", zh: "绕身光带", en: "Orbiting Light Ribbon", track: 0 },
    LayerDef { name: "中心耀斑", zh: "中心耀斑", en: "Center Flare", track: 0 },
];
const L_HEAL: [LayerDef; 9] = [
    LayerDef { name: "地面光晕", zh: "地面光晕", en: "Ground Halo", track: 0 },
    LayerDef { name: "地面光环", zh: "地面光环", en: "Ground Halo", track: 2 },
    LayerDef { name: "法阵符文", zh: "法阵符文", en: "Circle Runes", track: 2 },
    LayerDef { name: "圣光柱", zh: "圣光柱", en: "Holy Light Pillar", track: 0 },
    LayerDef { name: "上升光点", zh: "上升光点", en: "Rising Light Dots", track: 1 },
    LayerDef { name: "螺旋光带", zh: "螺旋光带", en: "Spiral Light Ribbon", track: 0 },
    LayerDef { name: "中心耀斑", zh: "中心耀斑", en: "Center Flare", track: 0 },
    LayerDef { name: "加号光点", zh: "加号光点", en: "Plus Sign Motes", track: 1 },
    LayerDef { name: "飘升叶片", zh: "飘升叶片", en: "Rising Leaves", track: 1 },
];
const L_SHADOW: [LayerDef; 10] = [
    LayerDef { name: "地面暗光", zh: "地面暗光", en: "Ground Dark Glow", track: 0 },
    LayerDef { name: "虚空法阵", zh: "虚空法阵", en: "Void Circle", track: 2 },
    LayerDef { name: "地面裂纹", zh: "地面裂纹", en: "Ground Crack", track: 2 },
    LayerDef { name: "背后暗烟", zh: "背后暗烟", en: "Back Dark Smoke", track: 1 },
    LayerDef { name: "暗影尖刺", zh: "暗影尖刺", en: "Shadow Spikes", track: 0 },
    LayerDef { name: "暗影触须", zh: "暗影触须", en: "Shadow Tendrils", track: 0 },
    LayerDef { name: "虚空裂隙球", zh: "虚空裂隙球", en: "Void Rift Sphere", track: 0 },
    LayerDef { name: "能量飞刃", zh: "能量飞刃", en: "Energy Blades", track: 1 },
    LayerDef { name: "飘升余烬", zh: "飘升余烬", en: "Rising Embers", track: 1 },
    LayerDef { name: "暗碎片", zh: "暗碎片", en: "Dark Shards", track: 1 },
];

/// 某类特效的全部分层定义。`kind < 8` 是原生 8 套；`kind >= 8` 对应打包进来的外部特效库。
pub fn layers_of(kind: usize) -> &'static [LayerDef] {
    match kind {
        0 => &L_FIRE,
        1 => &L_LIGHTNING,
        2 => &L_EXPLOSION,
        3 => &L_SMOKE,
        4 => &L_SNOW,
        5 => &L_MAGIC,
        6 => &L_HEAL,
        7 => &L_SHADOW,
        k => crate::vfx_lib::lib()
            .effects
            .get(k.saturating_sub(8))
            .map(|e| e.defs)
            .unwrap_or(&[]),
    }
}

/// 全开掩码。
pub fn all_layers(kind: usize) -> u32 {
    let n = layers_of(kind).len();
    if n >= 32 { u32::MAX } else { (1u32 << n) - 1 }
}

/// 取某层定义（越界返回 None）。
pub fn layer_def(kind: usize, layer: usize) -> Option<&'static LayerDef> {
    layers_of(kind).get(layer)
}

/// 单个粒子的确定性状态（位置 / 速度单位：米；age01：0 刚出生 → 1 消散）。
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct VfxParticle {
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub age01: f32,
    pub seed: f32,
}

fn frac(x: f32) -> f32 {
    x - x.floor()
}

#[allow(dead_code)]
fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-5 {
        [0.0, 1.0, 0.0]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

/// 纯函数粒子模拟（4 种基础形状），保留给预设/曲线测试与兼容接口。
#[allow(dead_code)]
pub fn vfx_particle_points(p: &VfxParams, t: f32) -> Vec<VfxParticle> {
    let life = p.lifetime.clamp(0.05, 10.0);
    let n = p.live_count();
    let rad = p.radius.max(0.0);
    let speed = p.speed_p.max(0.0);
    let noise = p.noise.clamp(0.0, 3.0);
    let turb = p.turbulence.clamp(0.0, 3.0);
    let g = p.gravity.clamp(-40.0, 40.0) * 2.4;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let fi = i as f32 + 1.0;
        let r1 = frac(fi * 0.618_034);
        let r2 = frac(fi * 12.9898);
        let r3 = frac(fi * 78.233);
        let r4 = frac(fi * 37.719);
        let r5 = frac(fi * 53.117);
        let r6 = frac(fi * 91.733);
        let r7 = frac(fi * 7.137);
        let phase = frac(t / life + i as f32 / n as f32);
        let age = phase * life;

        let (spawn, mut dir) = match p.shape % 4 {
            1 => {
                let az = r1 * std::f32::consts::TAU;
                let spread = 0.15 + r2 * 0.55;
                let dir = [spread.sin() * az.cos(), spread.cos(), spread.sin() * az.sin()];
                let sp = [
                    az.cos() * rad * r3 * 0.35,
                    0.0,
                    az.sin() * rad * r3 * 0.35,
                ];
                (sp, norm3(dir))
            }
            2 => {
                let sp = [
                    (r1 - 0.5) * 2.0 * rad,
                    (r2 - 0.5) * rad,
                    (r3 - 0.5) * 2.0 * rad,
                ];
                let d = [(r4 - 0.5) * 0.8, 0.75 + r5 * 0.5, (r6 - 0.5) * 0.8];
                (sp, norm3(d))
            }
            3 => {
                let az = r1 * std::f32::consts::TAU;
                let rr = rad * (0.78 + 0.22 * r2);
                let sp = [
                    az.cos() * rr,
                    (r3 - 0.5) * rad * 0.08,
                    az.sin() * rr,
                ];
                let d = [-az.sin(), 0.04 + r4 * 0.10, az.cos()];
                (sp, norm3(d))
            }
            _ => {
                let az = r1 * std::f32::consts::TAU;
                let uy = (r2 * 1.25 - 0.15).clamp(-1.0, 1.0);
                let sr = (1.0 - uy * uy).max(0.0).sqrt();
                let d = [sr * az.cos(), uy, sr * az.sin()];
                let sp = [
                    d[0] * rad * r3 * 0.5,
                    d[1] * rad * r3 * 0.5,
                    d[2] * rad * r3 * 0.5,
                ];
                (sp, norm3(d))
            }
        };
        if noise > 0.0 {
            let j = [
                (r4 - 0.5) * noise * 0.9,
                (r5 - 0.5) * noise * 0.45,
                (r6 - 0.5) * noise * 0.9,
            ];
            dir = norm3([dir[0] + j[0], dir[1] + j[1], dir[2] + j[2]]);
        }
        let mut pos = [
            spawn[0] + dir[0] * speed * age,
            spawn[1] + dir[1] * speed * age + 0.5 * g * age * age,
            spawn[2] + dir[2] * speed * age,
        ];
        let mut vel = [dir[0] * speed, dir[1] * speed + g * age, dir[2] * speed];
        if turb > 0.0 {
            let w = age * 4.5 + t * 1.6 + r7 * std::f32::consts::TAU;
            let k = age.min(1.5);
            pos[0] += w.sin() * turb * 0.28 * k;
            pos[1] += (w * 1.31 + r1 * 3.0).cos() * turb * 0.09 * k;
            pos[2] += (w * 0.73 + r2 * 4.0).sin() * turb * 0.18 * k;
            vel[0] += w.cos() * turb * 0.28;
            vel[1] += -(w * 1.31).sin() * turb * 0.09;
            vel[2] += (w * 0.73).cos() * turb * 0.18;
        }
        out.push(VfxParticle {
            pos,
            vel,
            age01: phase,
            seed: r3,
        });
    }
    out
}

// ══════════════════════════════════════════════════════════════════
// 数值 / 随机 / 颜色
// ══════════════════════════════════════════════════════════════════

fn mix3(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round().clamp(0.0, 255.0) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round().clamp(0.0, 255.0) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round().clamp(0.0, 255.0) as u8,
    ]
}

thread_local! {
    /// 当前正在绘制的那一层的材质混合（0 加色 · 1 滤色 · 2 叠加 · 3 正常）。
    /// egui 的画布只有固定的一套 alpha 混合状态，改不了逐 Mesh 的帧缓冲混合，
    /// 所以混合模式在出颜色这一步做色彩 / 透明度映射，让切模式时肉眼能看出明显差别。
    static CUR_BLEND: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// 进入一层配方时设置它的混合模式，离开（或提前 return）时自动恢复上一层。
struct BlendGuard(u8);
impl BlendGuard {
    fn set(blend: u8) -> Self {
        let prev = CUR_BLEND.with(|c| c.replace(blend & 3));
        BlendGuard(prev)
    }
}
impl Drop for BlendGuard {
    fn drop(&mut self) {
        CUR_BLEND.with(|c| c.set(self.0));
    }
}

/// 混合模式的色彩 / 透明度映射：0 加色 = 原样 · 1 滤色 = 抬暗部往白推 · 2 叠加 = 提对比 · 3 正常 = 更实、少白热溢散。
fn apply_blend(rgb: [u8; 3], a: f32, blend: u8) -> ([u8; 3], f32) {
    match blend & 3 {
        1 => {
            let f = |c: u8| {
                let x = c as f32 / 255.0;
                ((x + (1.0 - x) * 0.42) * 255.0).round().clamp(0.0, 255.0) as u8
            };
            (
                [f(rgb[0]), f(rgb[1]), f(rgb[2])],
                (a + (1.0 - a) * a * 0.5).clamp(0.0, 1.0),
            )
        }
        2 => {
            let f = |c: u8| {
                let x = c as f32 / 255.0;
                let y = if x < 0.5 {
                    2.0 * x * x
                } else {
                    1.0 - 2.0 * (1.0 - x) * (1.0 - x)
                };
                (y * 255.0).round().clamp(0.0, 255.0) as u8
            };
            (
                [f(rgb[0]), f(rgb[1]), f(rgb[2])],
                (a * 1.18).clamp(0.0, 1.0),
            )
        }
        3 => {
            let f = |c: u8| {
                ((c as f32 / 255.0 * 0.86 + 0.07) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            (
                [f(rgb[0]), f(rgb[1]), f(rgb[2])],
                (a * 1.32).clamp(0.0, 1.0),
            )
        }
        _ => (rgb, a),
    }
}

fn col_a(rgb: [u8; 3], a: f32) -> Color32 {
    let a = a.clamp(0.0, 1.0);
    let b = CUR_BLEND.with(|c| c.get());
    let (rgb, a) = if b == 0 { (rgb, a) } else { apply_blend(rgb, a, b) };
    Color32::from_rgba_unmultiplied(
        rgb[0],
        rgb[1],
        rgb[2],
        (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    )
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

fn hash_u(n: u32) -> f32 {
    let mut x = n.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    x = ((x >> ((x >> 28) + 4)) ^ x).wrapping_mul(277_803_737);
    x = (x >> 22) ^ x;
    (x & 0x00ff_ffff) as f32 / 16_777_216.0
}

struct Rng(u32);

impl Rng {
    fn new(seed: u32) -> Self {
        Self(seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223) | 1)
    }
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
    fn f(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / 16_777_216.0
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.f()
    }
    fn signed(&mut self) -> f32 {
        self.f() * 2.0 - 1.0
    }
}

fn cnt(live: usize, mini: bool, f: f32, min: usize, max: usize) -> usize {
    let k = if mini { 0.55 } else { 1.0 };
    let raw = (live as f32 * f * k).round() as usize;
    let lo = if mini { (min / 2).max(3) } else { min };
    let hi = if mini { (max / 2).max(lo + 2) } else { max };
    raw.clamp(lo, hi)
}

// ══════════════════════════════════════════════════════════════════
// 程序化贴图（fbm 烟团 / 柔光 / 彗星拖尾 / 星芒）
// ══════════════════════════════════════════════════════════════════

#[derive(Clone)]
struct VfxTex {
    glow: TextureHandle,
    puff: [TextureHandle; 4],
    streak: TextureHandle,
    flare: TextureHandle,
}

fn hash2u(x: u32, y: u32) -> f32 {
    let mut n = x.wrapping_mul(374_761_393).wrapping_add(y.wrapping_mul(668_265_263));
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    ((n ^ (n >> 16)) & 0x00ff_ffff) as f32 / 16_777_216.0
}

fn vnoise(x: f32, y: f32, seed: u32) -> f32 {
    let xi = x.floor();
    let yi = y.floor();
    let tx = x - xi;
    let ty = y - yi;
    let ux = tx * tx * (3.0 - 2.0 * tx);
    let uy = ty * ty * (3.0 - 2.0 * ty);
    let x0 = xi as i32 as u32;
    let y0 = yi as i32 as u32;
    let a = hash2u(x0.wrapping_add(seed * 7919), y0);
    let b = hash2u(x0.wrapping_add(1).wrapping_add(seed * 7919), y0);
    let c = hash2u(x0.wrapping_add(seed * 7919), y0.wrapping_add(1));
    let d = hash2u(x0.wrapping_add(1).wrapping_add(seed * 7919), y0.wrapping_add(1));
    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ab + (cd - ab) * uy
}

fn fbm2(x: f32, y: f32, seed: u32) -> f32 {
    let mut v = 0.0;
    let mut amp = 0.5;
    let mut fx = x;
    let mut fy = y;
    for o in 0..4 {
        v += vnoise(fx, fy, seed.wrapping_add(o * 37)) * amp;
        fx = fx * 2.03 + 13.7;
        fy = fy * 2.03 - 7.1;
        amp *= 0.5;
    }
    v
}

fn make_glow_pix(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let nx = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let ny = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r = (nx * nx + ny * ny).sqrt();
            let q = (1.0 - r).clamp(0.0, 1.0);
            let a = (q.powf(2.3) * 0.58 + q.powf(6.0) * 0.58).clamp(0.0, 1.0);
            let i = (y * n + x) * 4;
            out[i] = 255;
            out[i + 1] = 255;
            out[i + 2] = 255;
            out[i + 3] = (a * 255.0) as u8;
        }
    }
    out
}

fn make_puff_pix(n: usize, seed: u32) -> Vec<u8> {
    let mut out = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let nx = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let ny = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r = (nx * nx + ny * ny).sqrt();
            let base = (1.0 - r).clamp(0.0, 1.0);
            let s = seed as f32;
            let wx = fbm2(nx * 1.7 + s * 2.3, ny * 1.7 - s * 1.1, seed + 3) * 2.0 - 1.0;
            let wy = fbm2(nx * 1.7 - s * 1.7, ny * 1.7 + s * 2.9, seed + 17) * 2.0 - 1.0;
            let n1 = fbm2(nx * 2.6 + wx * 0.9 + s * 3.7, ny * 2.6 + wy * 0.9 - s * 1.3, seed + 41);
            let billow = fbm2(nx * 5.2 + s, ny * 5.2 - s, seed + 83);
            let density = (n1 - 0.48) * 1.55 + base * (0.92 + 0.28 * billow);
            let a = smoothstep(0.16, 0.72, density) * smoothstep(0.0, 0.20, base);
            let i = (y * n + x) * 4;
            // 贴图保留轻微明暗（中心/高处更亮），颜色再由顶点色染
            let lum = 205.0 + 50.0 * (base * 0.55 + n1 * 0.45);
            out[i] = lum.clamp(0.0, 255.0) as u8;
            out[i + 1] = lum.clamp(0.0, 255.0) as u8;
            out[i + 2] = lum.clamp(0.0, 255.0) as u8;
            out[i + 3] = (a * 242.0) as u8;
        }
    }
    out
}

fn make_streak_pix(w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            let v = ((y as f32 + 0.5) / h as f32) * 2.0 - 1.0;
            let half = 0.07 + 0.31 * u.powf(0.75);
            let across = (-(v / half).powi(2) * 1.9).exp();
            let along = u.powf(2.1);
            let cap = 1.0 - smoothstep(0.93, 1.0, u);
            let a = (across * along * cap).clamp(0.0, 1.0);
            let i = (y * w + x) * 4;
            out[i] = 255;
            out[i + 1] = 255;
            out[i + 2] = 255;
            out[i + 3] = (a * 255.0) as u8;
        }
    }
    out
}

fn make_flare_pix(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let nx = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let ny = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r = (nx * nx + ny * ny).sqrt();
            let theta = ny.atan2(nx);
            let q = (1.0 - r).clamp(0.0, 1.0);
            let core = q.powf(5.0) * 0.95 + q.powf(2.2) * 0.16;
            let rays = (0.60 * (theta * 2.0).cos().max(0.0).powf(22.0)
                + 0.28 * (theta * 2.0 + std::f32::consts::FRAC_PI_2).cos().max(0.0).powf(40.0))
                * q.powf(2.1);
            let a = (core + rays).clamp(0.0, 1.0);
            let i = (y * n + x) * 4;
            out[i] = 255;
            out[i + 1] = 255;
            out[i + 2] = 255;
            out[i + 3] = (a * 255.0) as u8;
        }
    }
    out
}

fn vfx_textures(ctx: &Context) -> VfxTex {
    let id = Id::new("vfx_render_textures_v1");
    if let Some(t) = ctx.data(|d| d.get_temp::<VfxTex>(id)) {
        return t;
    }
    let mk = |name: &str, w: usize, h: usize, pix: Vec<u8>| {
        ctx.load_texture(
            name,
            ColorImage::from_rgba_unmultiplied([w, h], &pix),
            TextureOptions::LINEAR,
        )
    };
    let glow = mk("vfx_glow", 128, 128, make_glow_pix(128));
    let puff = [
        mk("vfx_puff0", 128, 128, make_puff_pix(128, 3)),
        mk("vfx_puff1", 128, 128, make_puff_pix(128, 11)),
        mk("vfx_puff2", 128, 128, make_puff_pix(128, 23)),
        mk("vfx_puff3", 128, 128, make_puff_pix(128, 47)),
    ];
    let streak = mk("vfx_streak", 128, 32, make_streak_pix(128, 32));
    let flare = mk("vfx_flare", 256, 256, make_flare_pix(256));
    let t = VfxTex {
        glow,
        puff,
        streak,
        flare,
    };
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

// ══════════════════════════════════════════════════════════════════
// 批量精灵（同贴图合并成一张 Mesh）+ 透视投影
// ══════════════════════════════════════════════════════════════════

struct Batch {
    mesh: Mesh,
}

/// 地面圆环的 +Z 是「远/屏幕上方」（相机朝 +Z 看），与屏幕平面圆环的 y 向下相反；
/// 裁到上半/下半或象限时把角度镜像过来，保证「只留上半」在贴地环上也是屏幕上方那半圈。
fn ring_ground_start(a0: f32, sweep: f32, crop: [f32; 4]) -> f32 {
    let cr = clamp_uv_crop(crop);
    if (cr[3] - cr[1]) < 0.999 {
        -a0 - sweep
    } else {
        a0
    }
}

impl Batch {
    fn new(tex: &TextureHandle) -> Self {
        Self {
            mesh: Mesh::with_texture(tex.id()),
        }
    }
    fn push(&mut self, c: Pos2, half: Vec2, rot: f32, color: Color32) {
        self.push_uv(c, half, rot, [0.0, 0.0, 1.0, 1.0], color);
    }
    /// 带自定义贴图子矩形（u0,v0,u1,v1）的四边形：外部序列帧 / 引擎粒子贴图用。
    fn push_uv(&mut self, c: Pos2, half: Vec2, rot: f32, uv: [f32; 4], color: Color32) {
        if color.a() == 0 || half.x <= 0.01 || half.y <= 0.01 {
            return;
        }
        let (s, co) = rot.sin_cos();
        let base = self.mesh.vertices.len() as u32;
        let [u0, v0, u1, v1] = uv;
        let corners = [
            (-half.x, -half.y, u0, v0),
            (half.x, -half.y, u1, v0),
            (-half.x, half.y, u0, v1),
            (half.x, half.y, u1, v1),
        ];
        for (lx, ly, u, v) in corners {
            self.mesh.vertices.push(Vertex {
                pos: pos2(c.x + lx * co - ly * s, c.y + lx * s + ly * co),
                uv: pos2(u, v),
                color,
            });
        }
        self.mesh.indices.extend_from_slice(&[
            base,
            base + 1,
            base + 2,
            base + 2,
            base + 1,
            base + 3,
        ]);
    }
    /// 第 67 轮 · 内容拆分：只画贴图的 `crop` 子矩形，并把四边形几何同步缩到该子区域（不拉伸放大）。
    /// `uv` 是整张/图集单元的原始 UV；裁切在其中按比例套用。
    fn push_uv_crop(&mut self, c: Pos2, half: Vec2, rot: f32, uv: [f32; 4], crop: [f32; 4], color: Color32) {
        let cr = clamp_uv_crop(crop);
        if uv_crop_is_full(cr) {
            self.push_uv(c, half, rot, uv, color);
            return;
        }
        let uv2 = apply_uv_crop(uv, cr);
        let ox = (cr[0] + cr[2]) - 1.0; // 子矩形中心在 [-1,1] 里的偏移（-1..1）
        let oy = (cr[1] + cr[3]) - 1.0;
        let sx = cr[2] - cr[0];
        let sy = cr[3] - cr[1];
        let (s, co) = rot.sin_cos();
        let lx = ox * half.x;
        let ly = oy * half.y;
        let c2 = pos2(c.x + lx * co - ly * s, c.y + lx * s + ly * co);
        self.push_uv(c2, vec2(half.x * sx, half.y * sy), rot, uv2, color);
    }
    /// 四个任意屏幕点 + 对应 UV（顺序：左上、右上、左下、右下）：贴地法阵/光圈用。
    fn push_quad(&mut self, pts: [Pos2; 4], uv: [f32; 4], color: Color32) {
        if color.a() == 0 {
            return;
        }
        let base = self.mesh.vertices.len() as u32;
        let [u0, v0, u1, v1] = uv;
        let uvs = [(u0, v0), (u1, v0), (u0, v1), (u1, v1)];
        for i in 0..4 {
            self.mesh.vertices.push(Vertex {
                pos: pts[i],
                uv: pos2(uvs[i].0, uvs[i].1),
                color,
            });
        }
        self.mesh.indices.extend_from_slice(&[
            base,
            base + 1,
            base + 2,
            base + 2,
            base + 1,
            base + 3,
        ]);
    }
    /// 第 68 轮：环带按 uv_crop 做空间半区裁切并给出对应弧段几何与 UV。
    /// 返回 (起始角, 扫过角, 内半径, 外半径, 裁后 UV)。
    /// 第 69 轮：语义改为「屏幕/地面方位」而非材质 UV 圆周——只留右半就是屏幕右半圈（-90°..90°），
    /// 只留上半就是远/上侧半圈，连续切两次会收成对应象限的 1/4 弧；径向厚度保持不变（不把环带压窄）。
    fn ring_crop_shape(
        r_in: f32,
        r_out: f32,
        rot: f32,
        uv: [f32; 4],
        crop: [f32; 4],
    ) -> (f32, f32, f32, f32, [f32; 4]) {
        use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};
        let cr = clamp_uv_crop(crop);
        let ri = r_in.clamp(0.0, (r_out - 0.01).max(0.0));
        let du = (cr[2] - cr[0]).max(0.0);
        let dv = (cr[3] - cr[1]).max(0.0);
        let u_cut = du < 0.999;
        let v_cut = dv < 0.999;
        // 只切一刀（半圈）取该刀比例；横竖各切一刀（象限 1/4）取面积比。
        let span = if u_cut && v_cut {
            du * dv
        } else {
            du.min(dv)
        }
        .clamp(0.0, 1.0);
        let sweep = TAU * span;
        let u_right = (cr[0] + cr[2]) * 0.5 >= 0.5;
        let v_bottom = (cr[1] + cr[3]) * 0.5 >= 0.5;
        // 屏幕 y 向下 = 地面 +Z 朝镜头，所以角度 0 是右、+90° 是下/近、-90° 是上/远、180° 是左。
        let center_ang = if u_cut && v_cut {
            match (u_right, v_bottom) {
                (true, true) => FRAC_PI_4,
                (true, false) => -FRAC_PI_4,
                (false, true) => 3.0 * FRAC_PI_4,
                (false, false) => -3.0 * FRAC_PI_4,
            }
        } else if u_cut {
            if u_right { 0.0 } else { PI }
        } else if v_cut {
            if v_bottom { FRAC_PI_2 } else { -FRAC_PI_2 }
        } else {
            0.0
        };
        let start = if !u_cut && !v_cut {
            rot
        } else {
            rot + center_ang - sweep * 0.5
        };
        // UV：圆周方向只取与弧长等比例的一段贴图（不把整圈纹理压进半圈）；径向 V 保持整条。
        let duv = uv[2] - uv[0];
        let u0 = if u_cut {
            uv[0] + duv * cr[0]
        } else if v_cut && !v_bottom {
            uv[0] + duv * (1.0 - span)
        } else {
            uv[0]
        };
        let uv2 = [u0, uv[1], u0 + duv * span, uv[3]];
        (start, sweep, ri, r_out, uv2)
    }

    /// 屏幕平面圆环（朝镜头）：U 沿圆周、V 从内缘到外缘。crop 会把整圈裁成一段弧 / 一条窄环带。
    #[allow(clippy::too_many_arguments)]
    fn push_ring_screen(
        &mut self,
        c: Pos2,
        r_in: f32,
        r_out: f32,
        rot: f32,
        uv: [f32; 4],
        crop: [f32; 4],
        color: Color32,
        segs: u32,
    ) {
        if color.a() == 0 || r_out <= 0.05 {
            return;
        }
        let (a0, sweep, ri, ro, uv2) = Self::ring_crop_shape(r_in, r_out, rot, uv, crop);
        if ro <= ri + 0.01 || sweep <= 1e-4 {
            return;
        }
        let n = (((segs.clamp(8, 72) as f32) * (sweep / std::f32::consts::TAU)).round() as u32)
            .clamp(8, 72) as usize;
        let base = self.mesh.vertices.len() as u32;
        let [u0, v0, u1, v1] = uv2;
        for k in 0..=n {
            let f = k as f32 / n as f32;
            let a = a0 + f * sweep;
            let (s, co) = a.sin_cos();
            let u = u0 + (u1 - u0) * f;
            self.mesh.vertices.push(Vertex {
                pos: pos2(c.x + co * ri, c.y + s * ri),
                uv: pos2(u, v0),
                color,
            });
            self.mesh.vertices.push(Vertex {
                pos: pos2(c.x + co * ro, c.y + s * ro),
                uv: pos2(u, v1),
                color,
            });
        }
        for k in 0..n as u32 {
            let i0 = base + k * 2;
            self.mesh.indices.extend_from_slice(&[i0, i0 + 2, i0 + 1, i0 + 1, i0 + 2, i0 + 3]);
        }
    }

    /// 贴地圆环（XZ 平面，跟地面网格同一透视）：U 沿圆周、V 从内缘到外缘。crop 同样裁弧段与环带。
    #[allow(clippy::too_many_arguments)]
    fn push_ring_ground(
        &mut self,
        pr: &Proj,
        cx: f32,
        gy: f32,
        cz: f32,
        r_in: f32,
        r_out: f32,
        rot: f32,
        uv: [f32; 4],
        crop: [f32; 4],
        color: Color32,
        segs: u32,
    ) {
        if color.a() == 0 || r_out <= 0.02 {
            return;
        }
        let (a0, sweep, ri, ro, uv2) = Self::ring_crop_shape(r_in, r_out, rot, uv, crop);
        let a0 = ring_ground_start(a0, sweep, crop);
        if ro <= ri + 0.005 || sweep <= 1e-4 {
            return;
        }
        let n = (((segs.clamp(8, 72) as f32) * (sweep / std::f32::consts::TAU)).round() as u32)
            .clamp(8, 72) as usize;
        let base = self.mesh.vertices.len() as u32;
        let [u0, v0, u1, v1] = uv2;
        for k in 0..=n {
            let f = k as f32 / n as f32;
            let a = a0 + f * sweep;
            let (s, co) = a.sin_cos();
            let u = u0 + (u1 - u0) * f;
            self.mesh.vertices.push(Vertex {
                pos: pr.p([cx + co * ri, gy, cz + s * ri]),
                uv: pos2(u, v0),
                color,
            });
            self.mesh.vertices.push(Vertex {
                pos: pr.p([cx + co * ro, gy, cz + s * ro]),
                uv: pos2(u, v1),
                color,
            });
        }
        for k in 0..n as u32 {
            let i0 = base + k * 2;
            self.mesh.indices.extend_from_slice(&[i0, i0 + 2, i0 + 1, i0 + 1, i0 + 2, i0 + 3]);
        }
    }

    fn flush(&mut self, painter: &Painter) {
        if !self.mesh.indices.is_empty() {
            let tex_id = self.mesh.texture_id;
            let mesh = std::mem::replace(&mut self.mesh, Mesh::with_texture(tex_id));
            painter.add(Shape::mesh(mesh));
        }
    }
}

struct Sprites {
    glow: Batch,
    puff: [Batch; 4],
    streak: Batch,
    flare: Batch,
}

impl Sprites {
    fn new(tex: &VfxTex) -> Self {
        Self {
            glow: Batch::new(&tex.glow),
            puff: std::array::from_fn(|i| Batch::new(&tex.puff[i])),
            streak: Batch::new(&tex.streak),
            flare: Batch::new(&tex.flare),
        }
    }
    /// 柔光（半径/横向半径/纵向半径 像素）。
    fn glow_s(&mut self, c: Pos2, rx: f32, ry: f32, color: Color32) {
        self.glow.push(c, vec2(rx, ry), 0.0, color);
    }
    /// 烟团/火焰团（半径 px）。
    fn puff_s(&mut self, c: Pos2, radius: f32, rot: f32, color: Color32, variant: usize) {
        self.puff[variant % 4].push(c, vec2(radius, radius), rot, color);
    }
    /// 彗星拖尾：head 为亮头，dir 为运动方向（单位向量），len/width 像素。
    fn streak_s(&mut self, head: Pos2, dir: Vec2, len: f32, width: f32, color: Color32) {
        if len <= 0.5 || color.a() == 0 {
            return;
        }
        let d = if dir.length_sq() < 1e-6 {
            vec2(0.0, -1.0)
        } else {
            dir.normalized()
        };
        let c = head - d * (len * 0.5);
        self.streak
            .push(c, vec2(len * 0.5, width), d.y.atan2(d.x), color);
    }
    /// 星芒。
    fn flare_s(&mut self, c: Pos2, r: f32, rot: f32, color: Color32) {
        self.flare.push(c, vec2(r, r), rot, color);
    }
    fn emit(self, painter: &Painter) {
        let Sprites {
            glow,
            puff,
            streak,
            flare,
        } = self;
        let [p0, p1, p2, p3] = puff;
        for b in [glow, p0, p1, p2, p3, streak, flare] {
            if !b.mesh.indices.is_empty() {
                painter.add(Shape::mesh(b.mesh));
            }
        }
    }
}

/// 特效舞台相机（第 50 轮）：由中键操作修改，随 `ui.toml` 落盘。
/// `tx/tz` = 目标点在地面上的平移（米）；`yaw/pitch` = 环绕角度（度）；`dist` = 机位到目标距离（米）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VfxCam {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub tx: f32,
    pub tz: f32,
}

impl Default for VfxCam {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// 第 57 轮：视角吸附后的轴向（用于提示与视角预设显示）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfxAxis {
    Front,
    Top,
    Side,
    Back,
}

impl VfxAxis {
    pub fn zh(self) -> &'static str {
        match self {
            VfxAxis::Front => "正视图",
            VfxAxis::Top => "顶视图",
            VfxAxis::Side => "侧视图",
            VfxAxis::Back => "背视图",
        }
    }
}

impl VfxCam {
    /// 与 `STAGE_CAM` 相同的默认机位（高处斜向下俯视）。
    pub const DEFAULT: VfxCam = VfxCam {
        yaw: 18.0,
        pitch: 24.0,
        dist: 5.4,
        tx: 0.0,
        tz: 0.0,
    };
    /// 第 57 轮：允许压到水平正视图（0°）与接近垂直的顶视图（89°），Alt+中键才能吸附正 / 顶视图。
    pub const PITCH_MIN: f32 = 0.0;
    pub const PITCH_MAX: f32 = 89.0;
    /// 顶视图吸附后的俯仰角（不用 90°，避免投影分母为 0）。
    pub const TOP_PITCH: f32 = 89.0;
    /// 第 67 轮：远近 / 平移不再设窄边界——只保留避免除零 / 翻面的几何保护。
    pub const DIST_MIN: f32 = 0.35;
    pub const DIST_MAX: f32 = 300.0;

    /// 非法 / 越界值归一：yaw 折到 [-180, 180)，pitch / dist / 平移夹回可用范围。
    pub fn sanitize(self) -> Self {
        let d = Self::DEFAULT;
        let fin = |v: f32, fb: f32| if v.is_finite() { v } else { fb };
        let mut yaw = fin(self.yaw, d.yaw) % 360.0;
        if yaw > 180.0 {
            yaw -= 360.0;
        } else if yaw <= -180.0 {
            yaw += 360.0;
        }
        Self {
            yaw,
            pitch: fin(self.pitch, d.pitch).clamp(Self::PITCH_MIN, Self::PITCH_MAX),
            dist: fin(self.dist, d.dist).clamp(Self::DIST_MIN, Self::DIST_MAX),
            // 第 67 轮：视口平移没有边界（只挡住 NaN / Inf）
            tx: fin(self.tx, d.tx),
            tz: fin(self.tz, d.tz),
        }
    }

    pub fn is_default(self) -> bool {
        self.sanitize() == Self::DEFAULT
    }

    /// 中键平移：相机目标在地面上加 (dx, dz) 米。
    pub fn pan(self, dx: f32, dz: f32) -> Self {
        Self {
            tx: self.tx + dx,
            tz: self.tz + dz,
            ..self
        }
        .sanitize()
    }

    /// 旧测试接口：自由环绕（第 67 轮起界面统一用 viewport_nav::orbit_step）。
    #[cfg(test)]
    pub fn orbit(self, dx_px: f32, dy_px: f32) -> Self {
        Self {
            yaw: self.yaw - dx_px * 0.28,
            pitch: self.pitch + dy_px * 0.22,
            ..self
        }
        .sanitize()
    }

    /// 旧测试接口：等比缩放机位距离（界面统一用 viewport_nav::wheel_dist）。
    #[cfg(test)]
    pub fn zoom(self, dy_px: f32) -> Self {
        let dy = if dy_px.is_finite() { dy_px.clamp(-4000.0, 4000.0) } else { 0.0 };
        // 与统一滚轮同向：dy < 0（滚轮向上 / 上拖）= 拉近，dy > 0 = 推远
        let f = (dy * 0.003).exp();
        Self {
            dist: self.dist * f,
            ..self
        }
        .sanitize()
    }

    /// 第 57 轮：当前是否正好在某个轴向视角上（用于视角按钮显示）。保留平移 / 远近。
    pub fn view_axis(self) -> Option<VfxAxis> {
        let c = self.sanitize();
        if c.pitch >= Self::TOP_PITCH - 1.0 {
            return Some(VfxAxis::Top);
        }
        if c.pitch <= 1.0 {
            let yaw = ((c.yaw % 360.0) + 360.0) % 360.0;
            if yaw < 1.0 || (360.0 - yaw) < 1.0 {
                return Some(VfxAxis::Front);
            }
            if (yaw - 90.0).abs() < 1.0 || (yaw - 270.0).abs() < 1.0 {
                return Some(VfxAxis::Side);
            }
            if (yaw - 180.0).abs() < 1.0 {
                return Some(VfxAxis::Back);
            }
        }
        None
    }

    /// 预设：正视图（水平看向舞台；保留用户已平移 / 缩放的距离与目标）。
    pub fn preset_front(self) -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
            ..self
        }
        .sanitize()
    }

    /// 预设：顶视图（从正上方往下看）。
    pub fn preset_top(self) -> Self {
        Self {
            yaw: 0.0,
            pitch: Self::TOP_PITCH,
            ..self
        }
        .sanitize()
    }

    /// 预设：侧视图。
    pub fn preset_side(self) -> Self {
        Self {
            yaw: 90.0,
            pitch: 0.0,
            ..self
        }
        .sanitize()
    }

    /// 第 57 轮：Alt+中键旋转松手 / 靠近轴向时吸附。
    /// 俯仰 ≥ 81° → 顶视图（yaw 归 0）；俯仰 ≤ 8° 且水平角距 0/90/180° 12° 以内 → 吸附到最近轴向。
    #[cfg(test)]
    pub fn snap_axis(self) -> (Self, Option<VfxAxis>) {
        let c = self.sanitize();
        if c.pitch >= 81.0 {
            let s = Self {
                yaw: 0.0,
                pitch: Self::TOP_PITCH,
                ..c
            }
            .sanitize();
            return (s, Some(VfxAxis::Top));
        }
        if c.pitch <= 8.0 {
            let k = (c.yaw / 90.0).round();
            let target = k * 90.0;
            if (c.yaw - target).abs() <= 12.0 {
                let s = Self {
                    yaw: target,
                    pitch: 0.0,
                    ..c
                }
                .sanitize();
                let axis = s.view_axis();
                if axis.is_some() {
                    return (s, axis);
                }
            }
        }
        (c, None)
    }
}

fn stage_cam(cam: VfxCam) -> StageCam {
    let c = cam.sanitize();
    StageCam {
        yaw: c.yaw,
        pitch: c.pitch,
        dist: c.dist,
        tx: c.tx,
        tz: c.tz,
        ..STAGE_CAM
    }
}

/// 舞台相机参数：从高处斜向下俯视（世界坐标 Y 向上，地面 y = 0，+Z 朝远处）。单位：米 / 度。
#[derive(Clone, Copy)]
struct StageCam {
    yaw: f32,
    pitch: f32,
    dist: f32,
    target_y: f32,
    fov_y: f32,
    /// 视角平移（第 47 轮）：相机目标在地面上的偏移（米），鼠标中键拖动改它。
    tx: f32,
    tz: f32,
}

/// 主视口相机：机位抬高到约 3.2 m、向下俯视 24°，画面里能看到地平线、天空和一直铺到远处的网格地面。
const STAGE_CAM: StageCam = StageCam {
    yaw: 18.0,
    pitch: 24.0,
    dist: 5.4,
    target_y: 1.0,
    fov_y: 60.0,
    tx: 0.0,
    tz: 0.0,
};

/// 透视投影相机。`ppm` = 目标深度处 1 米对应多少像素（已乘特效缩放），
/// `pt` 返回 (屏幕坐标, 相对目标深度的透视倍率)。
#[derive(Clone, Copy)]
struct Proj {
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    /// 焦距（像素）
    fpx: f32,
    /// 主点（视轴落点，屏幕像素）
    cx: f32,
    cy: f32,
    /// 视轴到目标的距离（米）
    depth0: f32,
    ppm: f32,
    /// 地平线在屏幕上的 y（像素）
    horizon_y: f32,
    mini: bool,
    /// 特效自身变换：地面偏移（米）+ 整体缩放（1 = 原大小）+ 水平旋转（弧度）。地面 / 舞台永远用 0, 0, 1, 0。
    ox: f32,
    oz: f32,
    sc: f32,
    rot: f32,
}

fn build_proj(rect: Rect, cam: StageCam, mini: bool) -> Proj {
    let (sy, cyw) = cam.yaw.to_radians().sin_cos();
    let (sp, cp) = (-cam.pitch).to_radians().sin_cos();
    let fwd = [sy * cp, sp, cyw * cp];
    let right = [cyw, 0.0, -sy];
    let up = [-sy * sp, cp, -cyw * sp];
    let target = [cam.tx, cam.target_y, cam.tz];
    let eye = [
        target[0] - fwd[0] * cam.dist,
        target[1] - fwd[1] * cam.dist,
        target[2] - fwd[2] * cam.dist,
    ];
    let fpx = (rect.height() * 0.5) / (cam.fov_y.to_radians() * 0.5).tan();
    // 目标点落在画面中心略偏下：地面占大半，地平线留在画面上沿
    let cy = rect.center().y + rect.height() * 0.03;
    let horizon_y = cy - (-sp / cp) * fpx;
    Proj {
        eye,
        right,
        up,
        fwd,
        fpx,
        cx: rect.center().x,
        cy,
        depth0: cam.dist,
        ppm: fpx / cam.dist,
        horizon_y,
        mini,
        ox: 0.0,
        oz: 0.0,
        sc: 1.0,
        rot: 0.0,
    }
}

impl Proj {
    /// 特效局部坐标 (x, z) → 旋转后的 (x, z)；`rot == 0` 时原样返回。
    fn rot_xz(&self, x: f32, z: f32) -> (f32, f32) {
        if self.rot == 0.0 {
            return (x, z);
        }
        let (s, c) = self.rot.sin_cos();
        (x * c - z * s, x * s + z * c)
    }
    fn pt(&self, x: f32, y: f32, z: f32) -> (Pos2, f32) {
        let (xr, zr) = self.rot_xz(x, z);
        let s = self.sc;
        let rel = [
            self.ox + xr * s - self.eye[0],
            y * s - self.eye[1],
            self.oz + zr * s - self.eye[2],
        ];
        let cz = (rel[0] * self.fwd[0] + rel[1] * self.fwd[1] + rel[2] * self.fwd[2]).max(0.08);
        let k = self.fpx / cz;
        let sx = self.cx + (rel[0] * self.right[0] + rel[2] * self.right[2]) * k;
        let sy = self.cy - (rel[0] * self.up[0] + rel[1] * self.up[1] + rel[2] * self.up[2]) * k;
        (pos2(sx, sy), self.depth0 / cz)
    }
    fn p(&self, v: [f32; 3]) -> Pos2 {
        self.pt(v[0], v[1], v[2]).0
    }
    fn lw(&self) -> f32 {
        (self.ppm / 100.0).clamp(0.42, 1.25)
    }
    /// 视轴深度（米）：眼睛到某点的距离沿视线方向的分量；点在后面返回负值。
    fn depth_of(&self, v: [f32; 3]) -> f32 {
        let (xr, zr) = self.rot_xz(v[0], v[2]);
        let s = self.sc;
        let rel = [
            self.ox + xr * s - self.eye[0],
            v[1] * s - self.eye[1],
            self.oz + zr * s - self.eye[2],
        ];
        rel[0] * self.fwd[0] + rel[1] * self.fwd[1] + rel[2] * self.fwd[2]
    }
    /// 特效自己的投影：按片段的「位置 (ox, oz) + 缩放 scale + 水平旋转 rot」整体平移 / 放大 / 转向（地面网格与假人不动）。
    fn with_effect(&self, p: &VfxParams) -> Proj {
        let sc = if p.scale.is_finite() { p.scale.clamp(0.2, 4.0) } else { 1.0 };
        let ox = if p.ox.is_finite() { p.ox.clamp(-8.0, 8.0) } else { 0.0 };
        let oz = if p.oz.is_finite() { p.oz.clamp(-8.0, 8.0) } else { 0.0 };
        Proj {
            ppm: self.ppm * sc,
            ox,
            oz,
            sc,
            rot: clamp_rot(p.rot).to_radians(),
            ..*self
        }
    }
}

/// 世界空间线段 → 屏幕线段：先在相机近裁剪面（0.12 m）外裁一刀，整段都在镜头后面返回 None。
fn seg2(pr: &Proj, a: [f32; 3], b: [f32; 3]) -> Option<(Pos2, Pos2)> {
    const NEAR: f32 = 0.12;
    let da = pr.depth_of(a);
    let db = pr.depth_of(b);
    if da < NEAR && db < NEAR {
        return None;
    }
    let mut pa = a;
    let mut pb = b;
    if da < NEAR {
        let k = (NEAR - da) / (db - da);
        pa = [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k];
    } else if db < NEAR {
        let k = (NEAR - db) / (da - db);
        pb = [b[0] + (a[0] - b[0]) * k, b[1] + (a[1] - b[1]) * k, b[2] + (a[2] - b[2]) * k];
    }
    Some((pr.p(pa), pr.p(pb)))
}

/// 把屏幕像素位移换算成地面上的世界位移（米）：在预览里按住特效拖动时用（视口主相机）。
/// `(ox, oz, sc)` = 拖拽目标当前的位置 / 缩放（决定锚点深度）。
pub fn stage_px_to_ground(rect: Rect, cam: VfxCam, dx_px: f32, dy_px: f32, ox: f32, oz: f32, sc: f32) -> (f32, f32) {
    let pr = build_proj(rect, stage_cam(cam), false);
    let s = if sc.is_finite() { sc.clamp(0.2, 4.0) } else { 1.0 };
    let anchor = [if ox.is_finite() { ox } else { 0.0 }, 0.3 * s, if oz.is_finite() { oz } else { 0.0 }];
    let cz = pr.depth_of(anchor).max(0.6);
    let k = cz / pr.fpx.max(1.0);
    // 屏幕右移 → 沿相机 right 方向；屏幕下移 → 沿地面朝镜头方向（fwd 在地面上的投影，fwd[1] < 0）
    let a = dx_px * k;
    let b = dy_px * k / pr.fwd[1].min(-0.05);
    (
        a * pr.right[0] + b * pr.fwd[0],
        a * pr.right[2] + b * pr.fwd[2],
    )
}

/// 特效在地面上的锚点屏幕坐标（ox/oz 投影到 y = 0）——视口 Gizmo 的移动 / 缩放 / 旋转中心。
pub fn vfx_effect_anchor(rect: Rect, cam: VfxCam, p: &VfxParams) -> Pos2 {
    let pr = build_proj(rect, stage_cam(cam), false).with_effect(p);
    pr.p([0.0, 0.0, 0.0])
}

/// 鼠标中键平移视角（第 47 轮）：把屏幕像素位移换算成相机目标在地面上的位移（米）。
/// 场景要跟着鼠标走 → 相机目标往反方向挪；返回相机目标要加的 (Δtx, Δtz)。
pub fn stage_pan_delta(rect: Rect, cam: VfxCam, dx_px: f32, dy_px: f32) -> (f32, f32) {
    let pr = build_proj(rect, stage_cam(cam), false);
    // 目标点深度 = 眼到目标距离 depth0，目标点处 1 px ≈ depth0 / fpx 米
    let k = pr.depth0 / pr.fpx.max(1.0);
    let a = dx_px * k;
    let b = dy_px * k / pr.fwd[1].min(-0.05);
    (
        -(a * pr.right[0] + b * pr.fwd[0]),
        -(a * pr.right[2] + b * pr.fwd[2]),
    )
}

// ══════════════════════════════════════════════════════════════════
// 矢量绘制辅助（法阵 / 闪电 / 冲击环 / 光带）
// ══════════════════════════════════════════════════════════════════

fn glow_poly(painter: &Painter, pts: &[Pos2], closed: bool, width: f32, base: [u8; 3], alpha: f32) {
    if pts.len() < 2 || alpha <= 0.002 {
        return;
    }
    let mut v = pts.to_vec();
    if closed {
        v.push(pts[0]);
    }
    let w = width.max(0.55);
    let white = mix3(base, [255, 255, 255], 0.68);
    painter.add(Shape::line(
        v.clone(),
        Stroke::new((w * 4.4).max(1.0), col_a(base, alpha * 0.10)),
    ));
    painter.add(Shape::line(
        v.clone(),
        Stroke::new((w * 2.0).max(0.8), col_a(base, alpha * 0.30)),
    ));
    painter.add(Shape::line(v, Stroke::new(w, col_a(white, alpha * 0.94))));
}

fn floor_points(pr: &Proj, cx: f32, cz: f32, r: f32, y: f32, segs: usize) -> Vec<Pos2> {
    (0..segs)
        .map(|i| {
            let a = i as f32 / segs as f32 * std::f32::consts::TAU;
            pr.p([cx + a.cos() * r, y, cz + a.sin() * r])
        })
        .collect()
}

// ── 第 53 轮：地面互动动效（按压发亮光波 / 地裂）────────────────────────

/// 地面光波从按下到消散的时长（秒）。
const FLOOR_LIGHT_DUR: f32 = 1.0;
/// 地裂从炸开到余烬散去的时长（秒）。
const FLOOR_CRACK_DUR: f32 = 1.4;

fn floor_a(rgb: [u8; 3], a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        rgb[0],
        rgb[1],
        rgb[2],
        (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    )
}

/// 确定性伪随机（0..1）：地面裂纹 / 碎屑 / 放射光刺每帧长得一样，不闪。
fn floor_hash(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9E37_79B9).wrapping_add(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;
    (x & 0x00FF_FFFF) as f32 / 0x00FF_FFFF as f32
}

/// 局部坐标下，圆心到「机位正下方地面点」的距离 × 0.9：圆盘 / 环带不超过它，
/// 避免大半径或大缩放时地面多边形穿到镜头背后出现翻折。
fn floor_safe_radius(pr: &Proj, cx: f32, cz: f32) -> f32 {
    let f = pr.fwd[1];
    if f > -0.05 {
        return 30.0;
    }
    let t = pr.eye[1] / -f;
    let gx = pr.eye[0] + pr.fwd[0] * t;
    let gz = pr.eye[2] + pr.fwd[2] * t;
    let wx = pr.ox + cx * pr.sc;
    let wz = pr.oz + cz * pr.sc;
    let d = ((wx - gx).powi(2) + (wz - gz).powi(2)).sqrt() / pr.sc.max(0.05);
    (d * 0.90).clamp(0.45, 30.0)
}

/// 贴地实心圆盘（透视椭圆）。
fn floor_disk(painter: &Painter, pr: &Proj, cx: f32, cz: f32, r: f32, y: f32, col: Color32) {
    if r <= 0.02 || col.a() == 0 {
        return;
    }
    let pts = floor_points(pr, cx, cz, r, y, 56);
    painter.add(Shape::convex_polygon(pts, col, Stroke::NONE));
}

/// 贴地发光环（宽晕 + 白热芯）。
fn floor_ring_glow(
    painter: &Painter,
    pr: &Proj,
    cx: f32,
    cz: f32,
    r: f32,
    y: f32,
    rgb: [u8; 3],
    a: f32,
    w: f32,
) {
    if r <= 0.02 || a <= 0.003 {
        return;
    }
    let mut pts = floor_points(pr, cx, cz, r, y, 72);
    pts.push(pts[0]);
    painter.add(Shape::line(
        pts.clone(),
        Stroke::new((w * 4.0).max(1.5), floor_a(rgb, a * 0.24)),
    ));
    painter.add(Shape::line(
        pts,
        Stroke::new(w.max(0.7), floor_a(mix3(rgb, [255, 255, 255], 0.72), a)),
    ));
}

/// 贴地发光环带：内缘透明 → 中间亮 → 外缘透明（三层顶点颜色渐变，避免硬边）。
#[allow(clippy::too_many_arguments)]
fn floor_band(
    painter: &Painter,
    pr: &Proj,
    cx: f32,
    cz: f32,
    r_in: f32,
    r_mid: f32,
    r_out: f32,
    y: f32,
    c_in: Color32,
    c_mid: Color32,
    c_out: Color32,
    segs: usize,
) {
    if r_in < 0.01 || r_mid <= r_in || r_out <= r_mid {
        return;
    }
    let n = segs.clamp(12, 96);
    let mut mesh = Mesh::default();
    for k in 0..=n {
        let a = k as f32 / n as f32 * std::f32::consts::TAU;
        let (s, c) = a.sin_cos();
        mesh.colored_vertex(pr.p([cx + c * r_in, y, cz + s * r_in]), c_in);
        mesh.colored_vertex(pr.p([cx + c * r_mid, y, cz + s * r_mid]), c_mid);
        mesh.colored_vertex(pr.p([cx + c * r_out, y, cz + s * r_out]), c_out);
    }
    for k in 0..n as u32 {
        let b = k * 3;
        mesh.indices.extend_from_slice(&[
            b, b + 3, b + 1, b + 1, b + 3, b + 4,
            b + 1, b + 4, b + 2, b + 2, b + 4, b + 5,
        ]);
    }
    painter.add(Shape::mesh(mesh));
}

/// 贴地裂口带：沿裂纹折线铺一条横向 5 点的三角带——两侧是近黑暗缘，中间渐变到烧红亮缝，
/// 跟地面一起做透视压缩，看起来才像「地面被撕开、缝里发红」，而不是画在地上的一条亮线。
fn floor_crack_mesh(
    painter: &Painter,
    pr: &Proj,
    pts: &[[f32; 3]],
    w0: f32,
    w1: f32,
    dark: Color32,
    hot_rgb: [u8; 3],
    core_a: f32,
) {
    if pts.len() < 2 || core_a <= 0.0 {
        return;
    }
    let mut mesh = Mesh::default();
    let mid = Color32::from_rgba_unmultiplied(
        hot_rgb[0],
        hot_rgb[1],
        hot_rgb[2],
        (core_a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    );
    const ACROSS: usize = 5;
    for i in 0..pts.len() {
        let prev = if i == 0 { pts[0] } else { pts[i - 1] };
        let next = if i + 1 == pts.len() { pts[i] } else { pts[i + 1] };
        let (dx, dz) = (next[0] - prev[0], next[2] - prev[2]);
        let len = (dx * dx + dz * dz).sqrt().max(1e-5);
        let nx = -dz / len;
        let nz = dx / len;
        let f = i as f32 / (pts.len() - 1) as f32;
        let half = (w0 + (w1 - w0) * f) * 0.5;
        for (off, col) in [
            (-0.50f32, dark),
            (-0.30, dark),
            (0.0, mid),
            (0.30, dark),
            (0.50, dark),
        ] {
            mesh.colored_vertex(
                pr.p([pts[i][0] + nx * off * 2.0 * half, 0.006, pts[i][2] + nz * off * 2.0 * half]),
                col,
            );
        }
    }
    for i in 0..pts.len() as u32 - 1 {
        for k in 0..ACROSS as u32 - 1 {
            let a = i * ACROSS as u32 + k;
            let b = a + ACROSS as u32;
            mesh.indices.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// 裂纹折线 + 宽度收尖：返回暗面三角带（左 / 右缘）和中心亮缝的屏幕点。
#[cfg(test)]
fn floor_crack_shape(
    pr: &Proj,
    pts: &[[f32; 3]],
    w0: f32,
    w1: f32,
) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<Pos2>) {
    let mut left = Vec::with_capacity(pts.len());
    let mut right = Vec::with_capacity(pts.len());
    for i in 0..pts.len() {
        let prev = if i == 0 { pts[0] } else { pts[i - 1] };
        let next = if i + 1 == pts.len() { pts[i] } else { pts[i + 1] };
        let (dx, dz) = (next[0] - prev[0], next[2] - prev[2]);
        let len = (dx * dx + dz * dz).sqrt().max(1e-5);
        let nx = -dz / len;
        let nz = dx / len;
        let f = if pts.len() > 1 {
            i as f32 / (pts.len() - 1) as f32
        } else {
            0.0
        };
        let w = (w0 + (w1 - w0) * f) * 0.5;
        left.push([pts[i][0] + nx * w, 0.006, pts[i][2] + nz * w]);
        right.push([pts[i][0] - nx * w, 0.006, pts[i][2] - nz * w]);
    }
    let seam: Vec<Pos2> = pts.iter().map(|q| pr.p([q[0], 0.007, q[2]])).collect();
    (left, right, seam)
}

/// 光波：按下瞬间中心亮起，亮环 + 网格受光 + 放射光刺一起向四周推开。
fn draw_floor_light(painter: &Painter, pr: &Proj, p: &VfxParams, ft: f32, rgb: [u8; 3], power: f32) {
    if !(0.0..=FLOOR_LIGHT_DUR).contains(&ft) {
        return;
    }
    let u = (ft / FLOOR_LIGHT_DUR).clamp(0.0, 1.0);
    let safe = floor_safe_radius(pr, 0.0, 0.0);
    let rmax = clamp_floor_radius(p.floor_radius).min(safe * 0.96).max(0.3);
    let ease = 1.0 - (1.0 - u).powi(3);
    let r = (0.16 + (rmax - 0.16) * ease).max(0.16);
    let fade = (1.0 - u).powf(1.55);
    let a = (power * fade * 0.72).clamp(0.0, 1.0);
    if a <= 0.004 {
        return;
    }
    let hot = mix3(rgb, [255, 255, 255], 0.72);
    let soft = mix3(rgb, [255, 255, 255], 0.30);

    // 1) 地面被压亮的光池（波前推到哪，哪一片地面/网格就亮）
    floor_disk(painter, pr, 0.0, 0.0, r * 0.98, 0.004, floor_a(rgb, 0.060 * a));
    floor_disk(painter, pr, 0.0, 0.0, r * 0.58, 0.005, floor_a(soft, 0.055 * a));

    // 2) 网格受光：0.5 m 一档的网格线在光池里亮起来
    let grid_a = 0.36 * a;
    let n = (r / 0.5).floor() as i32;
    for k in -n..=n {
        let off = k as f32 * 0.5;
        let half = (r * r - off * off).max(0.0).sqrt();
        if half < 0.08 {
            continue;
        }
        let wr = 1.0 - (off.abs() / r).powf(1.4) * 0.55;
        let aa = (grid_a * wr).clamp(0.0, 1.0);
        let glow = floor_a(soft, aa * 0.20);
        let core = floor_a(hot, aa);
        for (q0, q1) in [
            ([off, 0.008, -half], [off, 0.008, half]),
            ([-half, 0.008, off], [half, 0.008, off]),
        ] {
            if let Some((pa, pb)) = seg2(pr, q0, q1) {
                painter.line_segment([pa, pb], Stroke::new(3.2_f32, glow));
                painter.line_segment([pa, pb], Stroke::new(1.15_f32, core));
            }
        }
    }

    // 3) 主波前：透明 → 亮 → 透明的发光环带 + 白热细环
    floor_band(
        painter,
        pr,
        0.0,
        0.0,
        r * 0.56,
        r * 0.965,
        (r * 1.05).min(safe * 0.99),
        0.009,
        floor_a(rgb, 0.0),
        floor_a(hot, (0.50 * a).clamp(0.0, 1.0)),
        floor_a(rgb, 0.0),
        72,
    );
    floor_ring_glow(
        painter,
        pr,
        0.0,
        0.0,
        r * 0.985,
        0.010,
        rgb,
        (0.95 * a).clamp(0.0, 1.0),
        (1.5 + 1.2 * power).clamp(1.2, 4.2),
    );

    // 4) 第二道内环（晚 0.10 s 出发，向外追主波前）
    if ft > 0.10 {
        let u2 = ((ft - 0.10) / (FLOOR_LIGHT_DUR * 0.78)).clamp(0.0, 1.0);
        let e2 = 1.0 - (1.0 - u2).powf(2.4);
        let r2 = (0.10 + (rmax * 0.74 - 0.10) * e2).max(0.1);
        let a2 = (power * (1.0 - u2).powf(1.8) * 0.55).clamp(0.0, 1.0);
        floor_ring_glow(
            painter,
            pr,
            0.0,
            0.0,
            r2.min(safe * 0.95),
            0.008,
            rgb,
            a2,
            (1.2 + 0.9 * power).clamp(1.0, 3.0),
        );
    }

    // 5) 中心按压闪光：按下去那一下最亮
    let flash = (1.0 - u * 2.6).max(0.0).powf(1.35) * power.clamp(0.2, 2.0);
    if flash > 0.02 {
        let fr = (0.55 + 0.35 * rmax).clamp(0.45, 1.9);
        floor_disk(painter, pr, 0.0, 0.0, fr, 0.011, floor_a(rgb, (0.18 * flash).clamp(0.0, 1.0)));
        floor_disk(painter, pr, 0.0, 0.0, fr * 0.62, 0.012, floor_a(soft, (0.30 * flash).clamp(0.0, 1.0)));
        floor_disk(painter, pr, 0.0, 0.0, fr * 0.34, 0.013, floor_a(hot, (0.60 * flash).clamp(0.0, 1.0)));
    }

    // 6) 12 条放射光刺
    let ray_a = (0.55 * a).clamp(0.0, 1.0);
    if ray_a > 0.01 {
        for i in 0..12 {
            let ang = i as f32 / 12.0 * std::f32::consts::TAU + (floor_hash(i * 13 + 5) - 0.5) * 0.18;
            let r0 = r * 0.55;
            let r1 = (r * (0.90 + floor_hash(i * 17 + 3) * 0.16)).min(safe * 0.97);
            if r1 <= r0 + 0.05 {
                continue;
            }
            let (sa, ca) = ang.sin_cos();
            if let Some((q0, q1)) = seg2(pr, [ca * r0, 0.010, sa * r0], [ca * r1, 0.010, sa * r1]) {
                painter.line_segment([q0, q1], Stroke::new(3.0_f32, floor_a(rgb, ray_a * 0.26)));
                painter.line_segment([q0, q1], Stroke::new(1.3_f32, floor_a(hot, ray_a)));
            }
        }
    }
}

/// 地裂：从落点炸开分叉裂缝（暗裂口 + 烧红亮缝），碎屑弹起后回落，余波慢慢收暗。
fn draw_floor_cracks(
    painter: &Painter,
    pr: &Proj,
    p: &VfxParams,
    ft: f32,
    rgb: [u8; 3],
    power: f32,
    with_flash: bool,
) {
    if !(0.0..=FLOOR_CRACK_DUR).contains(&ft) {
        return;
    }
    let u = (ft / FLOOR_CRACK_DUR).clamp(0.0, 1.0);
    let safe = floor_safe_radius(pr, 0.0, 0.0);
    let rmax = clamp_floor_radius(p.floor_radius).min(safe * 0.96).max(0.4);
    let grow = smoothstep(0.0, 0.26, u);
    if grow <= 0.02 {
        return;
    }
    let fade = if u < 0.58 {
        1.0
    } else {
        (1.0 - (u - 0.58) / 0.42).clamp(0.0, 1.0).powf(1.1)
    };
    let emb = (1.0 - u * 1.35).clamp(0.0, 1.0).powf(1.6);
    let glow = (0.95 * power.min(1.6) * emb).clamp(0.0, 1.0);
    let dark = floor_a([4, 3, 2], (0.96 * fade).clamp(0.0, 1.0));
    let hot = mix3(rgb, [255, 255, 255], 0.24);
    let white_hot = mix3(rgb, [255, 255, 255], 0.52);

    // 1) 中心被砸亮的地面 + 碎光（地裂单独用时才画中心闪）
    if with_flash {
        floor_disk(painter, pr, 0.0, 0.0, rmax * 0.42, 0.004, floor_a(rgb, 0.05 * power * fade));
        let flash = (1.0 - u * 2.2).max(0.0).powf(1.3) * power.clamp(0.2, 2.0);
        if flash > 0.02 {
            floor_disk(painter, pr, 0.0, 0.0, 0.52, 0.011, floor_a(rgb, (0.20 * flash).clamp(0.0, 1.0)));
            floor_disk(painter, pr, 0.0, 0.0, 0.30, 0.012, floor_a(hot, (0.55 * flash).clamp(0.0, 1.0)));
        }
    }

    // 2) 9 条主裂缝（带 2 条分叉）
    let n_main = 9usize;
    for i in 0..n_main {
        let ang0 = i as f32 / n_main as f32 * std::f32::consts::TAU
            + (floor_hash(i as u32 * 11 + 2) - 0.5) * 0.46;
        let r = rmax * (0.70 + 0.36 * floor_hash(i as u32 * 7 + 9));
        let steps = 6usize;
        let mut main: Vec<[f32; 3]> = Vec::with_capacity(steps + 1);
        main.push([0.0, 0.0, 0.0]);
        for j in 1..=steps {
            let f = j as f32 / steps as f32;
            let rr = r * grow * f.powf(0.86);
            let wob = (floor_hash(i as u32 * 53 + j as u32 * 31 + 7) - 0.5) * 0.34 * (0.35 + f);
            let a = ang0 + wob;
            main.push([a.cos() * rr, 0.0, a.sin() * rr]);
        }
        // 裂口要够宽才看得出「地面被撕开」：中心最宽、外端收尖，两侧黑缘夹着烧红亮缝
        let w0 = ((r * 0.082).clamp(0.075, 0.26) * (0.82 + 0.30 * floor_hash(i as u32 * 19 + 4)))
            .max(0.06);
        let w1 = w0 * 0.12;
        let core_a = (glow.max(0.34 * fade) * 1.55).clamp(0.0, 1.0);
        floor_crack_mesh(painter, pr, &main, w0, w1, dark, hot, core_a);
        let seam: Vec<Pos2> = main.iter().map(|q| pr.p([q[0], 0.0065, q[2]])).collect();
        painter.add(Shape::line(
            seam,
            Stroke::new(1.15_f32, floor_a(white_hot, (core_a * 0.72).clamp(0.0, 1.0))),
        ));
        // 分叉：从主裂缝 58% / 84% 处岔出去，越细越短
        for (bi, frac) in [0.58f32, 0.84f32].iter().enumerate() {
            let start_i = ((*frac * steps as f32).round() as usize).clamp(1, steps - 1);
            let base = main[start_i];
            let sign = if floor_hash(i as u32 * 29 + bi as u32 * 41 + 3) > 0.5 {
                1.0
            } else {
                -1.0
            };
            let ba = ang0 + sign * (0.45 + floor_hash(i as u32 * 37 + bi as u32 * 13 + 5) * 0.55);
            let blen = r * grow * (0.22 + 0.15 * floor_hash(i as u32 * 43 + bi as u32 * 17 + 1));
            let mut br: Vec<[f32; 3]> = Vec::with_capacity(4);
            br.push(base);
            for j in 1..=3 {
                let f = j as f32 / 3.0;
                let rr = blen * f;
                let wob = (floor_hash(i as u32 * 61 + bi as u32 * 23 + j as u32 * 7) - 0.5) * 0.5 * f;
                let a = ba + wob;
                br.push([base[0] + a.cos() * rr, 0.0, base[2] + a.sin() * rr]);
            }
            let bw0 = (w0 * 0.56).max(0.045);
            floor_crack_mesh(
                painter,
                pr,
                &br,
                bw0,
                bw0 * 0.12,
                dark,
                hot,
                core_a.max(0.28 * fade).clamp(0.0, 1.0),
            );
            let bseam: Vec<Pos2> = br.iter().map(|q| pr.p([q[0], 0.0065, q[2]])).collect();
            painter.add(Shape::line(
                bseam,
                Stroke::new(0.95_f32, floor_a(white_hot, (core_a * 0.42).clamp(0.0, 1.0))),
            ));
        }
    }

    // 3) 碎屑：从裂口弹起的小石块 / 火星，按抛物线落回
    let su = ((ft - 0.02) / (FLOOR_CRACK_DUR * 0.52)).clamp(0.0, 1.0);
    if ft > 0.02 && su < 1.0 {
        let h = (su * std::f32::consts::PI).sin();
        let sa = (1.0 - su).powf(0.6) * fade;
        let n = 16usize;
        for i in 0..n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU
                + floor_hash(i as u32 * 71 + 19) * 0.7;
            let rr = rmax * (0.12 + 0.62 * floor_hash(i as u32 * 83 + 11));
            let wy = h * (0.16 + 0.42 * floor_hash(i as u32 * 97 + 13));
            let w = [a.cos() * rr, wy, a.sin() * rr];
            let pos = pr.p(w);
            let ppm = px_scale(pr, w);
            let sz = (0.024 + 0.042 * floor_hash(i as u32 * 101 + 23)) * ppm * (0.45 + 0.55 * h);
            if sz < 1.0 {
                continue;
            }
            let rot = (su * 5.0 + floor_hash(i as u32 * 103 + 29) * 3.0) * (0.5 + h);
            let (s, c) = rot.sin_cos();
            let quad = [
                pos + vec2(c * sz, s * sz),
                pos + vec2(-s * sz * 0.7, c * sz * 0.7),
                pos + vec2(-c * sz * 0.85, -s * sz * 0.85),
                pos + vec2(s * sz * 0.55, -c * sz * 0.55),
            ];
            let is_ember = floor_hash(i as u32 * 109 + 31) > 0.68;
            let base = if is_ember { mix3(rgb, [255, 230, 190], 0.45) } else { [62, 55, 48] };
            painter.add(Shape::convex_polygon(
                quad.to_vec(),
                floor_a(base, (0.88 * sa).clamp(0.0, 1.0)),
                Stroke::new(1.0_f32, floor_a(hot, (0.35 * ga_or(glow, fade) * sa).clamp(0.0, 1.0))),
            ));
        }
    }
}

/// 碎屑描边用的小 helper：有发光时用发光，否则保持余烬色。
fn ga_or(glow: f32, fade: f32) -> f32 {
    if glow > 0.02 {
        glow
    } else {
        0.25 * fade
    }
}

/// 地面互动动效总入口：`local` = 片段本地时间（秒）；颜色 / 位置 / 缩放 / 强度全部跟随片段参数。
fn draw_ground_feedback(painter: &Painter, pr: &Proj, p: &VfxParams, local: f32) {
    let mode = p.floor_fx & 3;
    if mode == 0 {
        return;
    }
    let ft = local - clamp_floor_delay(p.floor_delay);
    if ft < 0.0 {
        return;
    }
    let epr = pr.with_effect(p);
    let rgb = p.floor_color();
    let power = clamp_floor_power(p.floor_power)
        * (0.55 + 0.45 * p.gain_mul.clamp(0.0, 1.0))
        * (p.brightness / 1.4).clamp(0.4, 1.6);
    let has_light = mode & 1 != 0;
    if has_light {
        draw_floor_light(painter, &epr, p, ft, rgb, power);
    }
    if mode & 2 != 0 {
        draw_floor_cracks(painter, &epr, p, ft, rgb, power, !has_light);
    }
}

/// 同一套特效的多层片段共用一份地面动效：按签名去重，避免 7 层叠 7 次亮度翻倍。
fn floor_fx_sig(p: &VfxParams, local: f32) -> u64 {
    let mut h = 1469598103934665603u64;
    let mut feed = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(1099511628211);
    };
    feed(p.kind as u64);
    feed(p.floor_fx as u64);
    for v in [
        p.ox,
        p.oz,
        p.scale,
        p.rot,
        p.floor_delay,
        p.floor_radius,
        p.floor_power,
        local,
    ] {
        feed((v * 1000.0).round() as i64 as u64);
    }
    for c in p.color.iter().chain(p.hi.iter()).chain(p.floor_tint.iter()) {
        feed(*c as u64);
    }
    for v in [p.hue, p.sat, p.warm, p.hi_amt, p.brightness, p.gain_mul] {
        feed((v * 1000.0).round() as i64 as u64);
    }
    h
}

// ── 第 52 轮：3D 细线 / 剑 / 光枪 / 雷击补强用的小工具 ──────────────
fn shade_rgb(base: [u8; 3], tint: [u8; 3]) -> [u8; 3] {
    [
        (base[0] as f32 * tint[0] as f32 / 255.0).clamp(0.0, 255.0) as u8,
        (base[1] as f32 * tint[1] as f32 / 255.0).clamp(0.0, 255.0) as u8,
        (base[2] as f32 * tint[2] as f32 / 255.0).clamp(0.0, 255.0) as u8,
    ]
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// 世界点处 1 米对应的屏幕像素数（跟透视走）。
fn px_scale(pr: &Proj, v: [f32; 3]) -> f32 {
    let (_, f) = pr.pt(v[0], v[1], v[2]);
    pr.ppm * f
}

/// 世界空间锥形光柱（粗细沿长度变化）：外晕 + 主体 + 白热芯，投影后是真正的 3D 线段。
fn beam3(
    painter: &Painter,
    pr: &Proj,
    a: [f32; 3],
    b: [f32; 3],
    wa: f32,
    wb: f32,
    base: [u8; 3],
    alpha: f32,
) {
    if alpha <= 0.004 {
        return;
    }
    let Some((pa, pb)) = seg2(pr, a, b) else {
        return;
    };
    let mid = lerp3(a, b, 0.5);
    let px = px_scale(pr, mid).max(0.2);
    let ha = (wa * 0.5 * px).clamp(0.4, 90.0);
    let hb = (wb * 0.5 * px).clamp(0.3, 90.0);
    let d = pb - pa;
    let len = d.length();
    if len < 0.35 {
        return;
    }
    let n = vec2(-d.y / len, d.x / len);
    let white = mix3(base, [255, 255, 255], 0.72);
    let halo = vec![
        pa + n * ha * 2.5,
        pb + n * hb * 2.5,
        pb - n * hb * 2.5,
        pa - n * ha * 2.5,
    ];
    painter.add(Shape::convex_polygon(halo, col_a(base, alpha * 0.14), Stroke::NONE));
    let body = vec![pa + n * ha, pb + n * hb, pb - n * hb, pa - n * ha];
    painter.add(Shape::convex_polygon(body, col_a(base, alpha * 0.66), Stroke::NONE));
    let core = vec![
        pa + n * ha * 0.27,
        pb + n * hb * 0.27,
        pb - n * hb * 0.27,
        pa - n * ha * 0.27,
    ];
    painter.add(Shape::convex_polygon(core, col_a(white, alpha * 0.90), Stroke::NONE));
    let cw = ((ha * hb).sqrt() * 0.15).clamp(0.9, 2.4);
    painter.add(Shape::line(vec![pa, pb], Stroke::new(cw, col_a(white, alpha))));
}

/// 一把 3D 发光长剑：护手 / 握柄 / 锥形剑身 / 白热刃线 / 侧棱高光。
#[allow(clippy::too_many_arguments)]
fn sword3(
    painter: &Painter,
    pr: &Proj,
    hilt: [f32; 3],
    tip: [f32; 3],
    ember: [u8; 3],
    gold: [u8; 3],
    hot: [u8; 3],
    alpha: f32,
) {
    if alpha <= 0.004 {
        return;
    }
    let d = [tip[0] - hilt[0], tip[1] - hilt[1], tip[2] - hilt[2]];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if len < 0.08 {
        return;
    }
    let dn = [d[0] / len, d[1] / len, d[2] / len];
    let cl = (dn[0] * dn[0] + dn[1] * dn[1]).sqrt().max(0.15);
    let cx = -dn[1] / cl;
    let cy = dn[0] / cl;
    let guard = 0.25;
    let g0 = [hilt[0] - cx * guard, hilt[1] - cy * guard, hilt[2]];
    let g1 = [hilt[0] + cx * guard, hilt[1] + cy * guard, hilt[2]];
    beam3(painter, pr, g0, g1, 0.072, 0.072, gold, alpha * 0.92);
    let grip_end = [
        hilt[0] - dn[0] * 0.30,
        hilt[1] - dn[1] * 0.30,
        hilt[2] - dn[2] * 0.30,
    ];
    beam3(
        painter,
        pr,
        grip_end,
        hilt,
        0.052,
        0.066,
        shade_rgb([118, 52, 26], gold),
        alpha * 0.9,
    );
    let b0 = [hilt[0] + dn[0] * 0.10, hilt[1] + dn[1] * 0.10, hilt[2] + dn[2] * 0.10];
    beam3(painter, pr, b0, tip, 0.088, 0.010, ember, alpha * 0.95);
    glow_poly(painter, &[pr.p(b0), pr.p(tip)], false, 2.0, hot, alpha * 0.95);
    let s0 = [b0[0], b0[1], b0[2] + 0.055];
    let s1 = [tip[0], tip[1], tip[2] + 0.055];
    glow_poly(painter, &[pr.p(s0), pr.p(s1)], false, 1.3, gold, alpha * 0.62);
    let (pc, _) = pr.pt(hilt[0], hilt[1], hilt[2]);
    let ppm = px_scale(pr, hilt);
    painter.circle_filled(pc, (0.075 * ppm).clamp(2.4, 9.0), col_a(gold, alpha * 0.95));
    painter.circle_filled(pc, (0.034 * ppm).clamp(1.1, 4.8), col_a([255, 246, 224], alpha));
}

/// 余烬之剑：两段挥砍弧光 + 中段插地燃烧的长剑（替掉原来只有一堆火团、看不到剑的问题）。
fn draw_sword_ember_proxy(painter: &Painter, pr: &Proj, tint: [u8; 3], gain: f32, t: f32) {
    let ember = shade_rgb([255, 106, 32], tint);
    let gold = shade_rgb([255, 196, 96], tint);
    let hot = mix3(gold, [255, 255, 255], 0.30);
    let g = gain.clamp(0.0, 1.6);
    let pivot = [0.16f32, 1.16, 0.18];
    let blade_len = 1.58f32;

    // ① 两段挥砍：上右 → 下右（第一击），下右 → 左上（第二击）
    let swings = [
        (0.0f32, 0.68f32, 1.08f32, -0.62f32),
        (1.82f32, 2.38f32, -0.52f32, 1.12f32),
    ];
    for (start, end, a0, a1) in swings {
        if t < start - 0.02 || t > end + 0.02 {
            continue;
        }
        let u = ((t - start) / (end - start)).clamp(0.0, 1.0);
        let e = 1.0 - (1.0 - u).powi(2);
        let ang = a0 + (a1 - a0) * e;
        let env = smoothstep(start, start + 0.06, t) * (1.0 - smoothstep(end - 0.18, end, t));
        let alpha = (env * g).clamp(0.0, 1.0);
        let mv = (a1 - a0).signum();
        // 拖尾弧光：沿刀尖轨迹从当前角往回扫一段，用内 / 外两条弧围成月牙形色带
        let span = (a1 - a0).abs() * 0.66;
        let n = 10;
        let mut prev: Option<(Pos2, Pos2, Pos2)> = None;
        let mut outer_pts: Vec<Pos2> = Vec::with_capacity(n + 1);
        for k in 0..=n {
            let f = k as f32 / n as f32;
            let aa = ang - mv * span * (1.0 - f);
            let dd = [aa.cos(), aa.sin(), 0.16];
            let at = |r: f32| {
                pr.p([
                    pivot[0] + dd[0] * r,
                    pivot[1] + dd[1] * r,
                    pivot[2] + dd[2] * r,
                ])
            };
            let cur = (
                at(blade_len * 0.34),
                at(blade_len * 0.78),
                at(blade_len * 1.04),
            );
            outer_pts.push(cur.2);
            if let Some((pi, pm, po)) = prev {
                let af = alpha * f;
                painter.add(Shape::convex_polygon(
                    vec![pi, po, cur.2, cur.0],
                    col_a(ember, af * 0.46),
                    Stroke::NONE,
                ));
                painter.add(Shape::convex_polygon(
                    vec![pm, po, cur.2, cur.1],
                    col_a(hot, af * 0.42),
                    Stroke::NONE,
                ));
            }
            prev = Some(cur);
        }
        if outer_pts.len() >= 2 {
            glow_poly(painter, &outer_pts, false, 2.0, gold, alpha * 0.80);
        }
        let sa = ang.sin();
        let ca = ang.cos();
        let d = [ca, sa, 0.16];
        let hilt = pivot;
        let tip = [
            hilt[0] + d[0] * blade_len,
            hilt[1] + d[1] * blade_len,
            hilt[2] + d[2] * blade_len,
        ];
        sword3(painter, pr, hilt, tip, ember, gold, hot, alpha);
    }

    // ② 两击之间：长剑插在角色右侧的地面上轻轻呼吸（不挡人物）
    if t > 0.56 && t < 1.94 {
        let env = smoothstep(0.56, 0.78, t) * (1.0 - smoothstep(1.72, 1.94, t));
        let pulse = 0.86 + 0.14 * (t * 5.2).sin();
        let sway = 0.05 * (t * 2.4).sin();
        let hilt = [0.64 + sway, 1.22, 0.20];
        let tip = [0.56, 0.04, 0.20];
        sword3(
            painter,
            pr,
            hilt,
            tip,
            ember,
            gold,
            hot,
            (env * pulse * g).clamp(0.0, 1.0),
        );
    }
}

/// 光枪四：四根冰蓝 / 紫边的长枪从高处斜插落地。
fn draw_lance4_proxy(painter: &Painter, pr: &Proj, tint: [u8; 3], gain: f32, t: f32) {
    let ice = shade_rgb([124, 158, 255], tint);
    let edge = shade_rgb([96, 76, 255], tint);
    let hot = mix3(ice, [255, 255, 255], 0.56);
    let g = gain.clamp(0.0, 1.6);
    let slots = [
        [-0.68f32, 0.14f32],
        [0.66f32, 0.12f32],
        [-0.30f32, -0.44f32],
        [0.34f32, -0.46f32],
    ];
    for (i, slot) in slots.iter().enumerate() {
        let st = i as f32 * 0.035;
        let age = t - st;
        if age < -0.01 || age > 0.62 {
            continue;
        }
        let fall = smoothstep(0.0, 0.16, age);
        let fade = 1.0 - smoothstep(0.46, 0.62, age);
        let env = (fade * g).clamp(0.0, 1.0);
        if env <= 0.004 {
            continue;
        }
        let tip_y = (2.85 - 2.72 * fall).max(0.05);
        let tip = [slot[0] * 0.58, tip_y, slot[1] * 0.58];
        let top = [slot[0] * 1.36, tip_y + 3.05, slot[1] * 1.36];
        let mid = lerp3(top, tip, 0.72);
        beam3(painter, pr, top, mid, 0.05, 0.08, edge, env * 0.55);
        beam3(painter, pr, mid, tip, 0.22, 0.012, ice, env * 0.95);
        glow_poly(painter, &[pr.p(top), pr.p(tip)], false, 2.0, hot, env * 0.9);
        let dx = tip[0] - top[0];
        let dy = tip[1] - top[1];
        let dl = (dx * dx + dy * dy).sqrt().max(0.05);
        let nx = -dy / dl;
        let ny = dx / dl;
        let g0 = [mid[0] - nx * 0.26, mid[1] - ny * 0.26, mid[2]];
        let g1 = [mid[0] + nx * 0.26, mid[1] + ny * 0.26, mid[2]];
        beam3(painter, pr, g0, g1, 0.062, 0.062, hot, env * 0.85);
        if fall > 0.86 {
            let (tp, _) = pr.pt(tip[0], tip[1], tip[2]);
            let ppm = px_scale(pr, tip);
            let pulse = 0.45 + 0.55 * (age * 20.0).sin().abs();
            painter.circle_filled(tp, (0.18 * ppm).clamp(5.0, 28.0), col_a(ice, env * 0.22 * pulse));
            painter.circle_filled(tp, (0.065 * ppm).clamp(2.0, 12.0), col_a(hot, env * 0.78));
        }
    }
}

/// 落雷重击：一道从高空劈下的 3D 折线闪电 + 两条分叉 + 落点爆闪。
fn draw_lightning_proxy(painter: &Painter, pr: &Proj, tint: [u8; 3], gain: f32, t: f32) {
    if t < 0.0 || t > 0.82 {
        return;
    }
    let env = if t < 0.05 {
        smoothstep(0.0, 0.03, t)
    } else {
        1.0 - smoothstep(0.44, 0.82, t)
    };
    if env <= 0.004 {
        return;
    }
    let seed = (t * 26.0).floor() as u32;
    let flick = 0.78 + 0.22 * hash_u(seed.wrapping_mul(7919).wrapping_add(13));
    let a = (env * flick * gain.clamp(0.0, 1.5)).clamp(0.0, 1.0);
    if a <= 0.004 {
        return;
    }
    let bolt = shade_rgb([204, 170, 255], tint);
    let hot = [246, 240, 255];
    let top = [-0.34f32, 8.8, -0.36];
    let hit = [0.58f32, 0.03, 0.28];
    for layer in 0..2 {
        let n = 16usize;
        let mut pts = Vec::with_capacity(n + 1);
        for i in 0..=n {
            let u = i as f32 / n as f32;
            let base = lerp3(top, hit, u);
            let amp = ((u * (1.0 - u)) * 4.0).sqrt()
                * if layer == 0 { 0.46 } else { 0.30 };
            let kx = seed.wrapping_mul(17).wrapping_add(i as u32 * 31 + layer * 7);
            let kz = seed.wrapping_mul(53).wrapping_add(i as u32 * 57 + layer * 11);
            let hx = hash_u(kx.wrapping_mul(2654435761)) - 0.5;
            let hz = hash_u(kz.wrapping_mul(2654435761)) - 0.5;
            let off = if layer == 0 { 0.0 } else { 0.55 };
            pts.push([
                base[0] + off * (1.0 - u) + hx * 2.0 * amp,
                base[1] + (hash_u(kx.wrapping_mul(40503)) - 0.5) * 0.24 * (1.0 - u),
                base[2] - off * (1.0 - u) + hz * 2.0 * amp,
            ]);
        }
        if let Some(last) = pts.last_mut() {
            *last = hit;
        }
        let screen: Vec<Pos2> = pts.iter().map(|v| pr.p(*v)).collect();
        let width = if layer == 0 { 4.4 } else { 2.2 };
        glow_poly(painter, &screen, false, width, bolt, a * if layer == 0 { 0.92 } else { 0.50 });
        if layer == 0 {
            painter.add(Shape::line(screen, Stroke::new(1.2_f32, col_a(hot, a * 0.95))));
        }
    }
    // 两条分叉
    for bi in 0..2 {
        let bu = if bi == 0 { 0.40f32 } else { 0.64f32 };
        let side = if bi == 0 { 1.0f32 } else { -1.0f32 };
        let mut cur = lerp3(top, hit, bu);
        let mut pts = vec![cur];
        for k in 1..=4 {
            let j = hash_u(
                seed.wrapping_mul(131)
                    .wrapping_add(((bi * 97 + k as i32 * 41) as u32).wrapping_mul(2654435761)),
            ) - 0.5;
            cur = [cur[0] + side * (0.22 + 0.10 * j), cur[1] - 0.22, cur[2] + j * 0.26];
            pts.push(cur);
        }
        let screen: Vec<Pos2> = pts.iter().map(|v| pr.p(*v)).collect();
        glow_poly(painter, &screen, false, 2.0, bolt, a * 0.66);
    }
    // 落点爆闪（头 0.18 s）
    if t < 0.18 {
        let (hp, _) = pr.pt(hit[0], hit[1], hit[2]);
        let ppm = px_scale(pr, hit);
        let k = 1.0 - t / 0.18;
        painter.circle_filled(hp, (0.38 * ppm).clamp(10.0, 42.0), col_a(bolt, a * 0.22 * k));
        painter.circle_filled(hp, (0.13 * ppm).clamp(4.0, 22.0), col_a(hot, a * 0.78 * k));
    }
}

fn floor_poly_pts(
    pr: &Proj,
    cx: f32,
    cz: f32,
    r: f32,
    sides: usize,
    rot: f32,
    y: f32,
) -> Vec<Pos2> {
    (0..sides)
        .map(|i| {
            let a = rot + i as f32 / sides as f32 * std::f32::consts::TAU;
            pr.p([cx + a.cos() * r, y, cz + a.sin() * r])
        })
        .collect()
}

/// 地面局部坐标：u 沿半径方向，v 沿切线方向（偏移量，米）。
fn floor_local(
    pr: &Proj,
    cx: f32,
    cz: f32,
    ang: f32,
    r: f32,
    u: f32,
    v: f32,
    y: f32,
) -> Pos2 {
    let (sa, ca) = ang.sin_cos();
    let x = cx + ca * (r + u) - sa * v;
    let z = cz + sa * (r + u) + ca * v;
    pr.p([x, y, z])
}

fn shape_xz(shape: usize, ang: f32, radius: f32, squash: f32) -> (f32, f32) {
    let (sa, ca) = ang.sin_cos();
    match shape % 4 {
        // 锥体：收束到中心
        1 => (ca * radius * 0.60, sa * radius * squash * 0.55),
        // 盒体：把圆形分布压到方形边界
        2 => {
            let m = 1.0 / ca.abs().max(sa.abs()).max(0.05);
            (ca * m * radius * 0.76, sa * m * radius * squash * 0.76)
        }
        // 圆环：整体外扩
        3 => (ca * radius * 1.12, sa * radius * squash * 1.12),
        // 球体：圆形分布
        _ => (ca * radius, sa * radius * squash),
    }
}

fn draw_rune(
    painter: &Painter,
    pr: &Proj,
    cx: f32,
    cz: f32,
    radius: f32,
    ang: f32,
    size: f32,
    seed: u32,
    base: [u8; 3],
    alpha: f32,
    width: f32,
) {
    let mut rng = Rng::new(seed * 7919 + 13);
    let seg = |u0: f32, v0: f32, u1: f32, v1: f32| {
        let p0 = floor_local(pr, cx, cz, ang, radius, u0 * size, v0 * size * 0.72, 0.015);
        let p1 = floor_local(pr, cx, cz, ang, radius, u1 * size, v1 * size * 0.72, 0.015);
        glow_poly(painter, &[p0, p1], false, width, base, alpha);
    };
    // 一条主竖笔 + 2~3 条随机的折线/横杠，像不同符文
    seg(-0.8, 0.0, 0.8, 0.0);
    let kind = (rng.next_u32() % 5) as usize;
    match kind {
        0 => {
            seg(-0.5, 0.0, 0.6, -0.5);
            seg(0.2, 0.0, -0.3, 0.55);
        }
        1 => {
            seg(-0.6, -0.5, 0.5, -0.5);
            seg(-0.3, 0.45, 0.7, 0.45);
        }
        2 => {
            seg(-0.7, -0.5, 0.1, 0.0);
            seg(0.1, 0.0, -0.7, 0.5);
            seg(0.1, 0.0, 0.8, 0.1);
        }
        3 => {
            seg(-0.5, -0.6, -0.5, 0.6);
            seg(0.5, -0.6, 0.5, 0.6);
            seg(-0.5, 0.0, 0.5, 0.0);
        }
        _ => {
            let j = rng.range(0.35, 0.65);
            seg(-0.5, -j, 0.5, j);
            seg(-0.5, j, 0.35, -j * 0.6);
        }
    }
}

fn floor_plus(
    painter: &Painter,
    pr: &Proj,
    cx: f32,
    cz: f32,
    radius: f32,
    ang: f32,
    size: f32,
    base: [u8; 3],
    alpha: f32,
    width: f32,
) {
    let a = floor_local(pr, cx, cz, ang, radius, -size, 0.0, 0.015);
    let b = floor_local(pr, cx, cz, ang, radius, size, 0.0, 0.015);
    let c = floor_local(pr, cx, cz, ang, radius, 0.0, -size, 0.015);
    let d = floor_local(pr, cx, cz, ang, radius, 0.0, size, 0.015);
    glow_poly(painter, &[a, b], false, width, base, alpha);
    glow_poly(painter, &[c, d], false, width, base, alpha);
}

fn draw_bolt(painter: &Painter, pts: &[Pos2], width: f32, base: [u8; 3], alpha: f32) {
    if pts.len() < 2 {
        return;
    }
    let w = width.max(0.75);
    let white = mix3(base, [255, 255, 255], 0.55);
    // 四层描边：超宽柔晕 → 中宽电光 → 细亮芯 → 白热丝
    painter.add(Shape::line(
        pts.to_vec(),
        Stroke::new(w * 9.0, col_a(base, alpha * 0.055)),
    ));
    painter.add(Shape::line(
        pts.to_vec(),
        Stroke::new(w * 4.4, col_a(base, alpha * 0.15)),
    ));
    painter.add(Shape::line(
        pts.to_vec(),
        Stroke::new(w * 1.9, col_a(mix3(base, [200, 215, 255], 0.45), alpha * 0.46)),
    ));
    painter.add(Shape::line(
        pts.to_vec(),
        Stroke::new(w * 0.9, col_a(white, alpha * 0.85)),
    ));
    painter.add(Shape::line(
        pts.to_vec(),
        Stroke::new((w * 0.34).max(0.55), col_a([255, 255, 255], alpha * 0.92)),
    ));
}

fn jagged(a: Pos2, b: Pos2, seed: u32, iters: usize, jitter: f32) -> Vec<Pos2> {
    let mut rng = Rng::new(seed);
    let mut pts = vec![a, b];
    let mut amp = (b - a).length() * jitter;
    for _ in 0..iters {
        let mut next = Vec::with_capacity(pts.len() * 2);
        for k in 0..pts.len() - 1 {
            let p0 = pts[k];
            let p1 = pts[k + 1];
            next.push(p0);
            let d = p1 - p0;
            let len = d.length().max(0.001);
            let perp = vec2(-d.y, d.x) / len;
            next.push(p0 + d * 0.5 + perp * (rng.signed() * amp));
        }
        next.push(*pts.last().unwrap());
        pts = next;
        amp *= 0.53;
    }
    pts
}

fn draw_plus(painter: &Painter, pos: Pos2, size: f32, rot: f32, base: [u8; 3], alpha: f32) {
    if alpha <= 0.003 || size <= 0.5 {
        return;
    }
    let (s, c) = rot.sin_cos();
    let ax = vec2(c, s) * size;
    let ay = vec2(-s, c) * size;
    let w = (size * 0.26).clamp(0.7, 2.2);
    glow_poly(painter, &[pos - ax, pos + ax], false, w, base, alpha);
    glow_poly(painter, &[pos - ay, pos + ay], false, w, base, alpha);
}

fn draw_leaf(
    painter: &Painter,
    pos: Pos2,
    angle: f32,
    len: f32,
    wid: f32,
    fill: [u8; 3],
    edge: [u8; 3],
    alpha: f32,
) {
    if alpha <= 0.01 || len <= 0.4 {
        return;
    }
    let (s, c) = angle.sin_cos();
    let to_screen = |lx: f32, ly: f32| pos + vec2(lx * c - ly * s, lx * s + ly * c);
    let pts = vec![
        to_screen(len, 0.0),
        to_screen(len * 0.15, wid),
        to_screen(-len * 0.85, wid * 0.35),
        to_screen(-len, 0.0),
        to_screen(-len * 0.85, -wid * 0.35),
        to_screen(len * 0.15, -wid),
    ];
    painter.add(Shape::convex_polygon(
        pts.clone(),
        col_a(fill, alpha * 0.72),
        Stroke::new(1.0_f32, col_a(edge, alpha * 0.8)),
    ));
    painter.line_segment(
        [to_screen(-len * 0.8, 0.0), to_screen(len * 0.85, 0.0)],
        Stroke::new(0.8_f32, col_a(edge, alpha * 0.55)),
    );
}

fn screen_poly(
    painter: &Painter,
    pts: &[Pos2],
    fill: Color32,
    edge: Color32,
    edge_w: f32,
) {
    if pts.len() < 3 {
        return;
    }
    painter.add(Shape::convex_polygon(
        pts.to_vec(),
        fill,
        Stroke::new(edge_w, edge),
    ));
}

// ══════════════════════════════════════════════════════════════════
// 环境：背景 / 地面 / 舞台主体 / 暗角
// ══════════════════════════════════════════════════════════════════

/// 天空：上深下浅的暮色渐变 + 地平线附近的暖雾（在地面网格之前画）。
fn draw_sky(painter: &Painter, rect: Rect, pr: &Proj) {
    let hy = pr.horizon_y.clamp(rect.top() - 1.0, rect.bottom() + 1.0);
    if hy <= rect.top() + 2.0 {
        return;
    }
    ui_kit::widgets::vgradient(
        painter,
        Rect::from_min_max(rect.min, pos2(rect.right(), hy)),
        Color32::from_rgb(0x1B, 0x26, 0x34),
        Color32::from_rgb(0x5E, 0x6E, 0x7C),
    );
    let band = (rect.height() * 0.14).max(10.0);
    ui_kit::widgets::vgradient(
        painter,
        Rect::from_min_max(
            pos2(rect.left(), (hy - band).max(rect.top())),
            pos2(rect.right(), hy),
        ),
        Color32::from_rgba_unmultiplied(0xE6, 0xD2, 0xB4, 0),
        Color32::from_rgba_unmultiplied(0xE6, 0xD2, 0xB4, 54),
    );
}

fn draw_floor_plane(painter: &Painter, rect: Rect, pr: &Proj, p: &VfxParams) {
    let hy = pr.horizon_y.clamp(rect.top() - 1.0, rect.bottom() - 1.0);
    // 地面底色：地平线处被雾照亮，越靠近镜头越暗 —— 整片铺到画面底边，不留悬空的「孤岛」
    ui_kit::widgets::vgradient(
        painter,
        Rect::from_min_max(pos2(rect.left(), hy), pos2(rect.right(), rect.bottom())),
        Color32::from_rgb(0x4E, 0x54, 0x58),
        Color32::from_rgb(0x13, 0x11, 0x10),
    );
    // 地平线：一条淡淡的高光把天和地分开
    painter.line_segment(
        [pos2(rect.left(), hy), pos2(rect.right(), hy)],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(224, 216, 202, 84)),
    );

    // 圆形舞台底盘（比地面略亮，给法阵 / 假人一个落脚的台面）
    let c = pr.pt(0.0, 0.0, 0.0).0;
    let plate = floor_points(pr, 0.0, 0.0, 2.6, 0.0, 72);
    painter.add(Shape::convex_polygon(
        plate,
        Color32::from_rgba_unmultiplied(44, 38, 33, 118),
        Stroke::new(1.0_f32, col_a([214, 202, 186], 0.16)),
    ));

    // 地面上的彩色环境反光（呼应特效颜色）
    let mut sp = Sprites::new(&vfx_textures(painter.ctx()));
    let gain = (p.brightness / 1.4).clamp(0.5, 1.5);
    let rx = 2.75 * pr.ppm;
    let ry = rx * 0.42;
    sp.glow_s(c, rx * 0.62, ry * 1.15, col_a(p.graded(), 0.13 * gain));
    sp.emit(painter);

    // ── 地面网格（世界空间直线 → 透视投影，一直铺到地平线）──────────────
    let grid_line = |a: f32| {
        Color32::from_rgba_unmultiplied(226, 216, 200, a.clamp(0.0, 255.0).round() as u8)
    };
    // 沿 Z 向远处的纵线：近处 0.5 m 一条，往外 1 / 2 / 4 / 8 m 逐级变疏，一直铺到 120 m
    let mut xs: Vec<f32> = (1..=16).map(|k| k as f32 * 0.5).collect();
    for &(start, step) in &[(8.0f32, 1.0f32), (16.0, 2.0), (24.0, 4.0), (40.0, 8.0)] {
        let mut x = start + step;
        while x <= 72.0 {
            xs.push(x);
            x += step;
        }
    }
    for &x in &xs {
        let fade = (1.0 - ((x - 5.0) / 34.0).clamp(0.0, 1.0)).powf(1.5);
        let alpha = 13.0 + 44.0 * fade;
        let col = grid_line(alpha);
        for sx in [-x, x] {
            if let Some((a, b)) = seg2(pr, [sx, 0.0, -8.0], [sx, 0.0, 120.0]) {
                painter.line_segment([a, b], Stroke::new(1.0_f32, col));
            }
        }
    }
    // 沿 X 的横线：0.5 m 一档，屏幕间距缩到 1.6 px 以下就停（自然收进地平线）
    let mut prev_y: Option<f32> = None;
    let mut z = 0.0f32;
    let mut step = 0.5f32;
    loop {
        let y = pr.pt(0.0, 0.0, z).0.y;
        if let Some(py) = prev_y {
            if z > 1.0 && (py - y).abs() < 1.6 {
                break;
            }
        }
        prev_y = Some(y);
        let fade = (1.0 - ((z - 4.0) / 38.0).clamp(0.0, 1.0)).powf(1.3);
        let major = ((z / 2.5) - (z / 2.5).round()).abs() < 1e-3;
        let alpha = if major { 30.0 + 34.0 * fade } else { 11.0 + 34.0 * fade };
        if let Some((a, b)) = seg2(pr, [-64.0, 0.0, z], [64.0, 0.0, z]) {
            painter.line_segment([a, b], Stroke::new(1.0_f32, grid_line(alpha)));
        }
        z += step;
        if z > 120.0 {
            break;
        }
        if z > 6.0 {
            step = 1.0;
        }
        if z > 30.0 {
            step = 2.5;
        }
    }
    // 镜头这一侧（特效前方）的横线
    for k in 1..=16 {
        let z = -(k as f32) * 0.5;
        if let Some((a, b)) = seg2(pr, [-64.0, 0.0, z], [64.0, 0.0, z]) {
            painter.line_segment([a, b], Stroke::new(1.0_f32, grid_line(15.0)));
        }
    }
    // 过原点的两条主线略亮，标出舞台中心
    if let Some((a, b)) = seg2(pr, [0.0, 0.004, -8.0], [0.0, 0.004, 120.0]) {
        painter.line_segment([a, b], Stroke::new(1.2_f32, col_a([236, 224, 206], 0.40)));
    }
    if let Some((a, b)) = seg2(pr, [-64.0, 0.004, 0.0], [64.0, 0.004, 0.0]) {
        painter.line_segment([a, b], Stroke::new(1.2_f32, col_a([236, 224, 206], 0.40)));
    }

    // 大圆环刻线（压暗，别抢特效主体）
    for (r, a) in [(2.35f32, 0.075f32), (1.55, 0.06), (0.92, 0.085)] {
        let pts = floor_points(pr, 0.0, 0.0, r, 0.006, 72);
        painter.add(Shape::line(
            {
                let mut v = pts.clone();
                v.push(pts[0]);
                v
            },
            Stroke::new(1.0_f32, col_a([214, 202, 186], a)),
        ));
    }
}

fn actor_shade(base: [u8; 3], shade: f32, gain: f32, rim: f32, rim_rgb: [u8; 3]) -> Color32 {
    let g = 0.94 + 0.06 * gain.clamp(0.5, 1.4);
    let k = shade * g;
    Color32::from_rgb(
        (base[0] as f32 * k + rim_rgb[0] as f32 * rim).clamp(0.0, 255.0) as u8,
        (base[1] as f32 * k + rim_rgb[1] as f32 * rim).clamp(0.0, 255.0) as u8,
        (base[2] as f32 * k + rim_rgb[2] as f32 * rim).clamp(0.0, 255.0) as u8,
    )
}

/// 第 51 轮：CC0 人物网格（Quaternius Casual Character，去掉原头部）+ 方块头。
/// 全部三角形按舞台相机做透视投影，法线做双光源明暗；背面剔除后按深度从远到近绘制。
fn draw_actor_mesh(
    painter: &Painter,
    pr: &Proj,
    p: &VfxParams,
    gain: f32,
    mesh: &crate::stage_actor::ActorMesh,
) {
    // 主光在镜头左上前方（跟相机走，环绕时人物始终有明暗层次），辅光从右下补一点
    let key = norm3([
        -0.44 * pr.right[0] + 0.78 * pr.up[0] - 0.56 * pr.fwd[0],
        -0.44 * pr.right[1] + 0.78 * pr.up[1] - 0.56 * pr.fwd[1],
        -0.44 * pr.right[2] + 0.78 * pr.up[2] - 0.56 * pr.fwd[2],
    ]);
    let fill = norm3([
        0.56 * pr.right[0] + 0.10 * pr.up[0] - 0.60 * pr.fwd[0],
        0.56 * pr.right[1] + 0.10 * pr.up[1] - 0.60 * pr.fwd[1],
        0.56 * pr.right[2] + 0.10 * pr.up[2] - 0.60 * pr.fwd[2],
    ]);
    let rim_rgb = p.graded();
    // (深度, 4 个屏幕点, 有效点数, 颜色, 是否描边)
    let mut parts: Vec<(f32, [Pos2; 4], u8, Color32, bool)> = Vec::with_capacity(mesh.tris.len() + 8);
    let eye = pr.eye;
    for t in &mesh.tris {
        let a = mesh.verts[t.i[0] as usize];
        let b = mesh.verts[t.i[1] as usize];
        let c = mesh.verts[t.i[2] as usize];
        let cx = (a[0] + b[0] + c[0]) / 3.0;
        let cy = (a[1] + b[1] + c[1]) / 3.0;
        let cz = (a[2] + b[2] + c[2]) / 3.0;
        let view = [eye[0] - cx, eye[1] - cy, eye[2] - cz];
        let facing = t.n[0] * view[0] + t.n[1] * view[1] + t.n[2] * view[2];
        if facing <= 0.0 {
            continue;
        }
        let depth = pr.depth_of([cx, cy, cz]);
        if depth < 0.12 {
            continue;
        }
        let diff = (t.n[0] * key[0] + t.n[1] * key[1] + t.n[2] * key[2]).max(0.0);
        let f2 = (t.n[0] * fill[0] + t.n[1] * fill[1] + t.n[2] * fill[2]).max(0.0);
        let vlen = (view[0] * view[0] + view[1] * view[1] + view[2] * view[2]).sqrt().max(1e-4);
        let rim = (1.0 - (facing / vlen).clamp(0.0, 1.0)).powi(2) * 0.20;
        let shade = 0.46 + 0.54 * diff + 0.14 * f2;
        let col = actor_shade(t.rgb, shade, gain, rim, rim_rgb);
        let (pa, _) = pr.pt(a[0], a[1], a[2]);
        let (pb, _) = pr.pt(b[0], b[1], b[2]);
        let (pc, _) = pr.pt(c[0], c[1], c[2]);
        // 细长三角剖分（自定义人物常见）如果叠同色描边，egui 的尖角 miter 会拉出横贯屏幕的长刺。
        // 改为纯填充 + 沿质心方向外扩 0.45px：既盖住相邻三角形的抗锯齿细缝，又不会产生 miter 长刺。
        let cx2 = (pa.x + pb.x + pc.x) / 3.0;
        let cy2 = (pa.y + pb.y + pc.y) / 3.0;
        let grow = |p: Pos2| -> Pos2 {
            let dx = p.x - cx2;
            let dy = p.y - cy2;
            let len = (dx * dx + dy * dy).sqrt();
            if len < 1e-3 {
                p
            } else {
                let k = (len + 0.45) / len;
                pos2(cx2 + dx * k, cy2 + dy * k)
            }
        };
        parts.push((depth, [grow(pa), grow(pb), grow(pc), pc], 3, col, false));
    }
    // 方块头：6 个面按同一套主/辅光着色，画出面与面之间的棱线（自定义模型 cube_size = 0，不画）
    let edge = Color32::from_rgba_unmultiplied(34, 29, 25, 175);
    if mesh.cube_size > 0.05 {
    for (quad, n) in crate::stage_actor::cube_faces(mesh) {
        let cx = (quad[0][0] + quad[1][0] + quad[2][0] + quad[3][0]) * 0.25;
        let cy = (quad[0][1] + quad[1][1] + quad[2][1] + quad[3][1]) * 0.25;
        let cz = (quad[0][2] + quad[1][2] + quad[2][2] + quad[3][2]) * 0.25;
        let view = [eye[0] - cx, eye[1] - cy, eye[2] - cz];
        let facing = n[0] * view[0] + n[1] * view[1] + n[2] * view[2];
        if facing <= 0.0 {
            continue;
        }
        let depth = pr.depth_of([cx, cy, cz]);
        if depth < 0.12 {
            continue;
        }
        let diff = (n[0] * key[0] + n[1] * key[1] + n[2] * key[2]).max(0.0);
        let f2 = (n[0] * fill[0] + n[1] * fill[1] + n[2] * fill[2]).max(0.0);
        let shade = 0.45 + 0.55 * diff + 0.16 * f2;
        let col = actor_shade(crate::stage_actor::CUBE_RGB, shade, gain, 0.0, rim_rgb);
        let pts = [
            pr.p(quad[0]),
            pr.p(quad[1]),
            pr.p(quad[2]),
            pr.p(quad[3]),
        ];
        parts.push((depth, pts, 4, col, true));
    }
    }
    parts.sort_by(|a, b| b.0.total_cmp(&a.0));
    // 第 68 轮：人物三角形一次性塞进单个 Mesh（每三角形 3 顶点 / 3 索引，全部 u32），
    // 不走「每三角形一个 Shape::convex_polygon」的逐形状抗锯齿路径——几千个细长三角走那条路
    // 会在高面数模型上把画面撕成满屏放射细线（实拍 GLB 5776 三角形复现）。
    // 方块头仍需描边，遇到它时先把当前人物 Mesh flush 掉，保持远→近遮挡顺序。
    let mut batch = Mesh::default();
    for (_, pts, n, col, outlined) in parts {
        if outlined {
            if !batch.indices.is_empty() {
                painter.add(Shape::Mesh(std::sync::Arc::new(std::mem::take(&mut batch))));
            }
            let poly = pts[..n as usize].to_vec();
            painter.add(Shape::convex_polygon(poly, col, Stroke::new(1.0_f32, edge)));
        } else {
            let base = batch.vertices.len() as u32;
            for k in 0..3 {
                batch.vertices.push(Vertex {
                    pos: pts[k],
                    uv: WHITE_UV,
                    color: col,
                });
            }
            batch.indices.extend_from_slice(&[base, base + 1, base + 2]);
        }
    }
    if !batch.indices.is_empty() {
        painter.add(Shape::Mesh(std::sync::Arc::new(batch)));
    }
}

fn draw_stage_actor(painter: &Painter, pr: &Proj, p: &VfxParams, stage: usize) {
    // 第 67 轮：第 4 个舞台 = 空舞台（什么模型都不画，只留特效与地面网格）
    // 第 68 轮：第 5 个舞台 = 自定义模型（.glb / .obj 导入，替换内置人物）
    // 第 70 轮：第 6 个舞台 = 半透明球体（30% 透明，能看清模型位置又不挡特效本体）
    if stage % 6 == 3 {
        return;
    }
    let ghost = stage % 6 == 5;
    let kind = if ghost { 1 } else { stage % 6 };
    let mut ghost_painter;
    let painter = if ghost {
        ghost_painter = painter.clone();
        ghost_painter.set_opacity(0.30);
        &ghost_painter
    } else {
        painter
    };
    let tex = vfx_textures(painter.ctx());
    let gain = (p.brightness / 1.4).clamp(0.5, 1.4);
    match kind {
        4 => {
            // 自定义舞台模型：没导入时什么都不画
            let Some(mesh) = crate::stage_actor::custom_model() else {
                return;
            };
            let (feet, f) = pr.pt(0.0, 0.0, 0.0);
            let ppm = pr.ppm * f;
            painter.add(Shape::ellipse_filled(
                pos2(feet.x, feet.y + 0.01 * ppm),
                vec2(0.68 * ppm, 0.18 * ppm),
                Color32::from_rgba_unmultiplied(0, 0, 0, 140),
            ));
            draw_actor_mesh(painter, pr, p, gain, &mesh);
        }
        1 => {
            // 球体
            let (c, f) = pr.pt(0.0, 0.78, 0.0);
            let r = 0.78 * pr.ppm * f;
            let (sh, _) = pr.pt(0.0, 0.0, 0.0);
            painter.add(Shape::ellipse_filled(
                pos2(sh.x, sh.y),
                vec2(r * 0.95, r * 0.28),
                Color32::from_rgba_unmultiplied(0, 0, 0, 130),
            ));
            painter.circle_filled(pos2(c.x + r * 0.05, c.y + r * 0.09), r, Color32::from_rgb(0x2A, 0x25, 0x21));
            painter.circle_filled(c, r * 0.95, Color32::from_rgb(0x48, 0x41, 0x3A));
            painter.circle_filled(
                pos2(c.x - r * 0.22, c.y - r * 0.24),
                r * 0.58,
                Color32::from_rgb(0x56, 0x4D, 0x44),
            );
            painter.circle_filled(
                pos2(c.x - r * 0.32, c.y - r * 0.34),
                r * 0.22,
                Color32::from_rgb(0x70, 0x63, 0x55),
            );
            // 环境色描边
            painter.circle_stroke(c, r * 0.95, Stroke::new(1.4_f32, col_a(p.graded(), 0.30 * gain)));
            let mut sp = Sprites::new(&tex);
            sp.glow_s(pos2(c.x - r * 0.1, c.y), r * 0.9, r * 0.9, col_a(p.graded(), 0.10 * gain));
            sp.emit(painter);
        }
        2 => {
            // 平面：高亮网格台
            let (c, _) = pr.pt(0.0, 0.0, 0.0);
            let pts = vec![
                pr.p([-1.7, 0.005, -1.2]),
                pr.p([1.7, 0.005, -1.2]),
                pr.p([1.7, 0.005, 1.2]),
                pr.p([-1.7, 0.005, 1.2]),
            ];
            painter.add(Shape::convex_polygon(
                pts,
                Color32::from_rgba_unmultiplied(60, 52, 44, 150),
                Stroke::new(1.0_f32, col_a(p.graded(), 0.35 * gain)),
            ));
            for i in -3..=3 {
                let x = i as f32 * 0.5;
                let a = pr.p([x, 0.008, -1.2]);
                let b = pr.p([x, 0.008, 1.2]);
                painter.line_segment(
                    [a, b],
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(235, 222, 205, 38)),
                );
            }
            for j in -2..=2 {
                let z = j as f32 * 0.5;
                let a = pr.p([-1.7, 0.009, z]);
                let b = pr.p([1.7, 0.009, z]);
                painter.line_segment(
                    [a, b],
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(235, 222, 205, 38)),
                );
            }
            let mut sp = Sprites::new(&tex);
            sp.glow_s(c, 2.2 * pr.ppm, 0.55 * pr.ppm, col_a(p.graded(), 0.10 * gain));
            sp.emit(painter);
        }
        _ => {
            // 第 51 轮：CC0 3D 人物（Quaternius Casual Character）+ 方块头
            let (feet, f) = pr.pt(0.0, 0.0, 0.0);
            let ppm = pr.ppm * f;
            painter.add(Shape::ellipse_filled(
                pos2(feet.x, feet.y + 0.01 * ppm),
                vec2(0.68 * ppm, 0.18 * ppm),
                Color32::from_rgba_unmultiplied(0, 0, 0, 140),
            ));
            painter.add(Shape::ellipse_filled(
                pos2(feet.x, feet.y + 0.005 * ppm),
                vec2(0.42 * ppm, 0.10 * ppm),
                Color32::from_rgba_unmultiplied(0, 0, 0, 80),
            ));
            draw_actor_mesh(painter, pr, p, gain, crate::stage_actor::mesh());
        }
    }
}

fn draw_vignette(painter: &Painter, rect: Rect, mini: bool) {
    let a = if mini { 60 } else { 104 };
    let h = rect.height();
    let w = rect.width();
    let black_a = |k: u8| Color32::from_rgba_unmultiplied(0, 0, 0, k);
    let band_v = (h * if mini { 0.18 } else { 0.20 }).max(6.0);
    ui_kit::widgets::vgradient(
        painter,
        Rect::from_min_size(rect.min, vec2(w, band_v)),
        black_a(a),
        black_a(0),
    );
    ui_kit::widgets::vgradient(
        painter,
        Rect::from_min_size(pos2(rect.left(), rect.bottom() - band_v), vec2(w, band_v)),
        black_a(0),
        black_a(a),
    );
    if !mini {
        let band_h = (w * 0.10).max(12.0);
        ui_kit::widgets::hgradient(
            painter,
            Rect::from_min_size(rect.min, vec2(band_h, h)),
            black_a((a as u16 * 3 / 4) as u8),
            black_a(0),
        );
        ui_kit::widgets::hgradient(
            painter,
            Rect::from_min_size(pos2(rect.right() - band_h, rect.top()), vec2(band_h, h)),
            black_a(0),
            black_a((a as u16 * 3 / 4) as u8),
        );
    }
}

// ══════════════════════════════════════════════════════════════════
// 特效配方
// ══════════════════════════════════════════════════════════════════

// ── 外部特效（序列帧 / 引擎转换层）────────────────────────────────

// ── 第 48 轮：显存贴图句柄的字节预算 LRU ─────────────────────────────
//
// 原图句柄（`vfx_ext_tex`）与高光染色变体（`vfx_ext_tex_hi`）以前一个永久存放在 ctx 临时数据里
// （1046 张全解过一遍就是 ~400 MB 显存，只增不减）、一个是只有 8 格的 thread_local。
// 现在两者都按「最近用过的排最后」的 LRU 管理，按解码后 RGBA 字节数计预算，
// 超了就从最久没用的开始丢句柄（egui 会释放对应 GL 贴图）。
// 缓存挂在各自的 `egui::Context` 上，测试里多个临时 ctx 互不串句柄。

#[derive(Clone)]
struct GpuTexEntry {
    key: u64,
    h: TextureHandle,
    bytes: usize,
}

#[derive(Clone)]
pub struct GpuTexCache {
    entries: Vec<GpuTexEntry>,
    bytes: usize,
    cap_bytes: usize,
    cap_n: usize,
}

impl GpuTexCache {
    pub fn new(cap_bytes: usize, cap_n: usize) -> Self {
        Self {
            entries: Vec::new(),
            bytes: 0,
            cap_bytes,
            cap_n,
        }
    }

    pub fn get(&mut self, key: u64) -> Option<TextureHandle> {
        let pos = self.entries.iter().position(|e| e.key == key)?;
        let e = self.entries.remove(pos);
        let h = e.h.clone();
        self.entries.push(e);
        Some(h)
    }

    pub fn put(&mut self, key: u64, h: TextureHandle, bytes: usize) {
        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            let old = self.entries.remove(pos);
            self.bytes -= old.bytes;
        }
        while !self.entries.is_empty()
            && (self.bytes + bytes > self.cap_bytes || self.entries.len() >= self.cap_n)
        {
            let old = self.entries.remove(0);
            self.bytes -= old.bytes;
        }
        self.bytes += bytes;
        self.entries.push(GpuTexEntry { key, h, bytes });
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// 原图句柄缓存：160 MB 预算（一屏缩略图 + 主视口 + 来回切几个特效都够）。
pub const EXT_TEX_BUDGET: usize = 160 * 1024 * 1024;
/// 高光染色变体缓存：64 MB 预算、最多 64 张（拖高光强度时中间档位会轮换，靠 LRU 自动释放）。
pub const HI_TEX_BUDGET: usize = 64 * 1024 * 1024;
pub const HI_TEX_MAX_N: usize = 64;

impl Default for GpuTexCache {
    fn default() -> Self {
        Self::new(EXT_TEX_BUDGET, usize::MAX)
    }
}

/// 高光变体专用句柄缓存（不同的 `Default` 预算，靠包装类型区分）。
#[derive(Clone)]
pub struct HiTexCache(GpuTexCache);

impl Default for HiTexCache {
    fn default() -> Self {
        Self(GpuTexCache::new(HI_TEX_BUDGET, HI_TEX_MAX_N))
    }
}

/// 取一张打包贴图的 egui 句柄。
/// 像素由后台线程解码（`tex_cache`）：第一次用到时本帧先返回 None，解好后会自动请求重绘补上画面；
/// 句柄放在 160 MB 预算的 LRU 里，滚动 / 预览再多特效显存也不会只增不减。
fn vfx_ext_tex(ctx: &Context, idx: usize) -> Option<TextureHandle> {
    let id = Id::new("vfx_gpu_ext_lru_v2");
    if let Some(h) = ctx.data_mut(|d| d.get_temp_mut_or_default::<GpuTexCache>(id).get(idx as u64)) {
        return Some(h);
    }
    let px = crate::tex_cache::pixels(ctx, idx)?;
    let opts = if px.nearest {
        TextureOptions::NEAREST
    } else {
        TextureOptions::LINEAR
    };
    let img = ColorImage::from_rgba_unmultiplied([px.w as usize, px.h as usize], &px.px);
    let handle = ctx.load_texture(format!("vfx_ext_{idx}"), img, opts);
    let bytes = px.px.len();
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<GpuTexCache>(id)
            .put(idx as u64, handle.clone(), bytes)
    });
    Some(handle)
}

fn ext_layer_uv(layer: &crate::vfx_lib::ExtLayer, age: f32) -> [f32; 4] {
    let base = layer.uv;
    match layer.anim {
        Some(([cols, rows], fps)) => {
            let total = cols.max(1).saturating_mul(rows.max(1)).max(1);
            let fi = ((age.max(1e-4) * fps.max(1.0)).floor() as u32) % total;
            let cx = fi % cols.max(1);
            let cy = fi / cols.max(1);
            let du = (base[2] - base[0]) / cols.max(1) as f32;
            let dv = (base[3] - base[1]) / rows.max(1) as f32;
            [
                base[0] + cx as f32 * du,
                base[1] + cy as f32 * dv,
                base[0] + (cx + 1) as f32 * du,
                base[1] + (cy + 1) as f32 * dv,
            ]
        }
        None => base,
    }
}

/// 像素 / 颜色的亮度（Rec.601，0..1）。
fn luma01(rgb: [u8; 3]) -> f32 {
    (0.299 * rgb[0] as f32 + 0.587 * rgb[1] as f32 + 0.114 * rgb[2] as f32) / 255.0
}

/// 高光权重：亮度 ≤ 0.55 完全不上色，≥ 0.95 全力上色，中间平滑过渡。
fn hi_weight(l: f32) -> f32 {
    smoothstep(0.55, 0.95, l)
}

/// 单个颜色往高光色偏：只有亮度够高的像素才吃高光色，暗部 / 暖色保留原样。
/// 加色发光层最多偏 75%，实体层最多偏 30%；高光强度为 0（或 NaN）时原样返回。
fn hi_tint_px(rgb: [u8; 3], hi: [u8; 3], hi_amt: f32, add: bool, l: f32) -> [u8; 3] {
    let amt = if hi_amt.is_finite() {
        hi_amt.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if amt <= 1e-4 {
        return rgb;
    }
    let w = amt * if add { 0.75 } else { 0.30 } * hi_weight(l);
    if w <= 1e-4 {
        return rgb;
    }
    mix3(rgb, hi, w)
}

/// 把一张 RGBA 贴图里「够亮」的像素往高光色偏：亮度用预乘值（颜色亮度 × alpha）。
/// 灰度发光图（键出后是白字 + 渐变 alpha）是白芯吃高光色、柔边保持白；
/// 彩色火焰贴图是白热中心吃高光色、橙黄外焰保持暖色。
fn tint_hi_pixels(px: &mut [u8], hi: [u8; 3], hi_amt: f32, add: bool) {
    for c in px.chunks_exact_mut(4) {
        let a = c[3] as f32 / 255.0;
        if a <= 0.004 {
            continue;
        }
        let l = luma01([c[0], c[1], c[2]]) * a;
        let out = hi_tint_px([c[0], c[1], c[2]], hi, hi_amt, add, l);
        c[0] = out[0];
        c[1] = out[1];
        c[2] = out[2];
    }
}

/// 高光染色变体的缓存 key：贴图号 + 高光色 + 强度 + 加色（沿用原来的打包方式）。
fn hi_tex_key(idx: usize, hi: [u8; 3], q: u8, add: bool) -> u64 {
    let hq = [hi[0] >> 3, hi[1] >> 3, hi[2] >> 3];
    (idx as u64 & 0x7ff)
        | ((hq[0] as u64) << 11)
        | ((hq[1] as u64) << 16)
        | ((hq[2] as u64) << 21)
        | ((q as u64) << 26)
        | ((add as u64) << 32)
}

/// 取一张带高光染色的外部贴图：高光强度为 0 直接用原图；否则生成（或复用缓存）「亮部染成高光色」的变体。
fn vfx_ext_tex_hi(ctx: &Context, idx: usize, hi: [u8; 3], hi_amt: f32, add: bool) -> Option<TextureHandle> {
    vfx_ext_tex_hi_blend(ctx, idx, hi, hi_amt, add, 0)
}

/// 同上，并把混合模式（1 滤色 / 2 叠加 / 3 正常）逐像素烘进贴图变体：
/// 序列帧整张精灵表逐像素改 RGB / alpha，切混合模式时画面幅度明显（不再只改顶点色）。
fn vfx_ext_tex_hi_blend(
    ctx: &Context,
    idx: usize,
    hi: [u8; 3],
    hi_amt: f32,
    add: bool,
    blend: u8,
) -> Option<TextureHandle> {
    let amt = if hi_amt.is_finite() {
        hi_amt.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let blend = blend & 3;
    let q = ((amt * if add { 0.75 } else { 0.30 }) * 32.0).round() as u8;
    if q == 0 && blend == 0 {
        return vfx_ext_tex(ctx, idx);
    }
    let key = hi_tex_key(idx, hi, q, add) | ((blend as u64) << 33);
    let id = Id::new("vfx_gpu_hi_lru_v2");
    if let Some(h) = ctx.data_mut(|d| d.get_temp_mut_or_default::<HiTexCache>(id).0.get(key)) {
        return Some(h);
    }
    // 像素走后台解码缓存：已解好直接拿 → 只在 UI 线程做一次染色 / 混合烘焙（~0.2 ms）+ 上传
    let px = crate::tex_cache::pixels(ctx, idx)?;
    let mut p = (*px).clone();
    if q > 0 {
        tint_hi_pixels(&mut p.px, hi, amt, add);
    }
    if blend != 0 {
        for c in p.px.chunks_exact_mut(4) {
            if c[3] == 0 {
                continue;
            }
            let a = c[3] as f32 / 255.0;
            let (rgb, a2) = apply_blend([c[0], c[1], c[2]], a, blend);
            c[0] = rgb[0];
            c[1] = rgb[1];
            c[2] = rgb[2];
            c[3] = (a2.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    let opts = if p.nearest {
        TextureOptions::NEAREST
    } else {
        TextureOptions::LINEAR
    };
    let img = ColorImage::from_rgba_unmultiplied([p.w as usize, p.h as usize], &p.px);
    let handle = ctx.load_texture(format!("vfx_ext_hi_{idx}_{q}_{blend}"), img, opts);
    let bytes = p.px.len();
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<HiTexCache>(id)
            .0
            .put(key, handle.clone(), bytes)
    });
    Some(handle)
}

/// 顶点色（不做混合模式映射；混合已烘进贴图时用）。
fn col_plain(rgb: [u8; 3], a: f32) -> Color32 {
    let a = a.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (a * 255.0 + 0.5) as u8)
}

/// 当前层的混合模式（由 `BlendGuard` 设置）。
fn current_blend() -> u8 {
    CUR_BLEND.with(|c| c.get())
}

/// 引擎层粒子世界位置：带父层链接时叠加父层对应粒子的当前位置（父子随动）。
/// 父层粒子按 `i % parent.count` 对齐；父层不在存活期时按首 / 尾位置钳住，子层仍贴着父层轨迹走。
fn ext_layer_world_pos(ext: &crate::vfx_lib::LibEffect, li: usize, t: f32, pi: u32, depth: u32) -> [f32; 3] {
    let Some(l) = ext.layers.get(li) else {
        return [0.0; 3];
    };
    let age = (t - (l.offset + pi as f32 * l.interval)).clamp(0.0, l.life);
    let own = l.pos_at(age / l.life);
    if depth < 8 {
        if let Some(p) = l.parent {
            if let Some(pl) = ext.layers.get(p) {
                let ppi = pi % pl.count.max(1);
                let base = ext_layer_world_pos(ext, p, t, ppi, depth + 1);
                return [base[0] + own[0], base[1] + own[1], base[2] + own[2]];
            }
        }
    }
    own
}

/// 外部特效绘制：序列帧整套画一张四边形；引擎特效按层画粒子（贴地层放地面透视四边形）。
/// 第 73 轮 · 实时着色器（GLSL）：把第 `sid` 套着色器铺在特效锚点上，尺寸按世界米 × 当前像素比例。
/// 只在 pass 1 画一次（在人物上面），视口 / 左栏缩略图 / 裁剪预览都共用。
fn draw_shader_effect(painter: &Painter, pr: &Proj, p: &VfxParams, sid: u8, t: f32) {
    let Some(def) = crate::shader_fx::def(sid) else {
        return;
    };
    let (center, af) = pr.pt(0.0, def.anchor_y, 0.0);
    let r = (def.world * pr.ppm * af).clamp(6.0, 6000.0);
    let rect = Rect::from_center_size(center, vec2(r * 2.0, r * 2.0));
    if !rect.intersects(painter.clip_rect()) {
        return;
    }
    if let Some(shape) = crate::shader_fx::shader_shape(painter.ctx(), rect, p, sid, t) {
        painter.add(shape);
    }
}

fn draw_external(painter: &Painter, pr: &Proj, p: &VfxParams, t: f32, pass: usize) {
    let lib = crate::vfx_lib::lib();
    let Some(ext) = lib.effects.get(p.kind.saturating_sub(8)) else {
        return;
    };
    // 第 73 轮：实时着色器走 GL 回调，不读贴图、不烘变体
    if let Some(sid) = ext.shader {
        if pass == 1 {
            draw_shader_effect(painter, pr, p, sid, t);
        }
        return;
    }
    let gain = (p.brightness / 1.4).clamp(0.15, 2.5) * p.gain_mul.clamp(0.0, 1.0);
    if gain <= 0.001 {
        return;
    }
    let tint = p.graded();
    // 第 67 轮 · 内容拆分：材质 / 序列帧只保留 [u0,v0,u1,v1] 这一块
    let crop = clamp_uv_crop(p.uv_crop);

    // ① 序列帧（PVFX / 像素）：整张特效就是一个会动的精灵表
    if let Some(sheet) = &ext.sheet {
        if pass == 0 || !p.has_layer(0) {
            return;
        }
        // 高光色走「亮部染色贴图」：只有够亮的像素偏青 / 偏高光色，暗部与暖色保持原样；
        // 混合模式（滤色 / 叠加 / 正常）逐像素烘成贴图变体，幅度明显
        let blend = current_blend();
        let Some(tex) = vfx_ext_tex_hi_blend(painter.ctx(), sheet.tex, p.hi, p.hi_amt, sheet.add, blend) else {
            return;
        };
        let frames = sheet.frames.max(1);
        let raw_f = t.max(0.0) * sheet.fps;
        let fi = if sheet.looping {
            raw_f.floor().rem_euclid(frames as f32) as u32
        } else {
            raw_f.floor().clamp(0.0, (frames - 1) as f32) as u32
        };
        let cols = sheet.cols.max(1);
        let rows = sheet.rows.max(1);
        let cx = fi % cols;
        let cy = (fi / cols).min(rows - 1);
        let uv = [
            cx as f32 / cols as f32,
            cy as f32 / rows as f32,
            (cx + 1) as f32 / cols as f32,
            (cy + 1) as f32 / rows as f32,
        ];
        let a = (gain * if sheet.add { 1.25 } else { 1.15 }).clamp(0.0, 1.0);
        // 混合模式已烘进贴图（rgb / alpha 都改），顶点色只乘主色 tint（不再重复做混合映射）
        let col = col_plain(tint, a);
        let mut batch = Batch::new(&tex);
        if sheet.flat {
            // 贴地素材（法阵 / 脉冲环 / 地裂 / 屏障）：按地面透视四边形铺放，随地形呈俯视透视
            let r = (sheet.world * 0.5).max(0.06);
            let gy = 0.02;
            // 第 67 轮 · 内容拆分：贴地四边形也只铺裁切后的子矩形（不拉伸）
            let (x0, x1) = (-r + 2.0 * r * crop[0], -r + 2.0 * r * crop[2]);
            let (z0, z1) = (-r + 2.0 * r * crop[1], -r + 2.0 * r * crop[3]);
            let corner = |dx: f32, dz: f32| pr.p([dx, gy, dz]);
            let pts = [
                corner(x0, z0),
                corner(x1, z0),
                corner(x0, z1),
                corner(x1, z1),
            ];
            batch.push_quad(pts, apply_uv_crop(uv, crop), col);
        } else {
            let (c, f) = pr.pt(0.0, 0.95, 0.0);
            let half_h = sheet.world * 0.5 * pr.ppm * f;
            let half_w = half_h * sheet.fw.max(1.0) / sheet.fh.max(1.0);
            batch.push_uv_crop(c, vec2(half_w, half_h), 0.0, uv, crop, col);
        }
        batch.flush(painter);
        return;
    }

    // ② 引擎层：每层一种贴图、一批粒子（逐粒子曲线 + 父子随动 + 环带圆周 UV）
    let sword_ember = ext.key.ends_with("/Sword_Ember");
    let flame_eff = ext.key.ends_with("/Flame");
    for (li, layer) in ext.layers.iter().enumerate() {
        if !p.has_layer(li) {
            continue;
        }
        let lname = ext.defs.get(li).map(|d| d.name).unwrap_or("");
        // 余烬之剑：巨幅 Flash / Blur 会把人物糊成一个光球，去掉后由下面的 3D 剑 + 弧光接管
        if sword_ember && matches!(lname, "Flash" | "Flash 2" | "Blur 5") {
            continue;
        }
        // 烈焰：白热闪光层降透明度，避免键出后核心过曝成白团
        let layer_gain = if flame_eff {
            match lname {
                "Flash" => 0.44,
                "Flash 2" => 0.34,
                "Blur" => 0.16,
                _ => 1.0,
            }
        } else {
            1.0
        };
        let ring = layer.ring;
        let track_flat = ext
            .defs
            .get(li)
            .map(|d| d.track == 2)
            .unwrap_or(false);
        let flat = match ring {
            Some(r) => r.mode == 0,
            None => track_flat,
        };
        let want_pass = if flat { 0 } else { 1 };
        if want_pass != pass {
            continue;
        }
        // 高光色走「亮部染色贴图」：白热核心偏青，橙黄外焰 / 暗部保持原色
        let Some(tex) = vfx_ext_tex_hi(painter.ctx(), layer.tex, p.hi, p.hi_amt, layer.add) else {
            continue;
        };
        let n = layer.count.clamp(1, 48);
        // 每层的着色：主色（含色相 / 饱和 / 冷暖）；高光色已烘进贴图，不再整层乘
        // 同批粒子本来靠发射器的随机速度散开；转换时只保留了单个轨迹，
        // 这里给多粒子一个确定性的圆盘散射，避免几十张图叠在同一点糊成白团。
        let spread = if n > 1 && !flat && ring.is_none() { 0.42 } else { 0.0 };
        let jitter_amp = if n > 1 { 0.11 } else { 0.0 };
        let mut batch = Batch::new(&tex);
        for i in 0..n {
            let spawn = layer.offset + i as f32 * layer.interval;
            let age = t - spawn;
            if age < 0.0 || age > layer.life {
                continue;
            }
            let a01 = (age / layer.life).clamp(0.0, 1.0);
            let h1 = hash_u(i.wrapping_mul(7919).wrapping_add(li as u32 * 131 + 7));
            let h2 = hash_u(i.wrapping_mul(3571).wrapping_add(li as u32 * 53 + 23));
            let h3 = hash_u(i.wrapping_mul(104_729).wrapping_add(li as u32 * 17 + 3));
            // 位置曲线（12 采样点）：带父层链接时叠加父层粒子的实时位置
            let mut pos = ext_layer_world_pos(ext, li, t, i, 0);
            pos[0] += (h1 - 0.5) * jitter_amp;
            pos[1] += (h2 - 0.5) * jitter_amp * 0.6;
            pos[2] += (h3 - 0.5) * jitter_amp;
            if spread > 0.0 {
                let ang = h1 * std::f32::consts::TAU;
                let rad = spread * (0.25 + 0.75 * h2.sqrt());
                pos[0] += ang.cos() * rad;
                pos[2] += ang.sin() * rad;
                pos[1] += (h3 - 0.38) * spread * 0.55;
            }
            // 尺寸 / 旋转 / 颜色都按逐粒子曲线取（缩放曲线、缓动颜色不再只有直线）
            let [w, h] = layer.scl_at(a01);
            if w <= 0.0008 || h <= 0.0008 {
                continue;
            }
            let mut env = 1.0f32;
            if layer.fade_in > 1e-4 {
                env *= smoothstep(0.0, layer.fade_in.min(layer.life), age);
            }
            if layer.fade_out > 1e-4 {
                let fo = layer.fade_out.min(layer.life);
                env *= 1.0 - smoothstep(layer.life - fo, layer.life, age);
            }
            if env <= 0.003 {
                continue;
            }
            let cc = layer.col_at(a01);
            let alpha = (cc[3] as f32 / 255.0 * env * gain * layer_gain
                * if layer.add { 1.2 } else { 1.0 })
                .clamp(0.0, 1.0);
            // 走 col_a：外部引擎层同样吃右侧「混合模式」（加色 / 滤色 / 叠加 / 正常）的色彩 / 透明度映射
            let col = col_a(
                [
                    ((cc[0] as f32 * tint[0] as f32 / 255.0).round()).clamp(0.0, 255.0) as u8,
                    ((cc[1] as f32 * tint[1] as f32 / 255.0).round()).clamp(0.0, 255.0) as u8,
                    ((cc[2] as f32 * tint[2] as f32 / 255.0).round()).clamp(0.0, 255.0) as u8,
                ],
                alpha,
            );
            let raw_uv = ext_layer_uv(layer, age);
            let uv = apply_uv_crop(raw_uv, crop);
            let rot = layer.rot_at(a01).to_radians();
            if let Some(rg) = ring {
                // 环带贴图：按圆周扫 U、内外缘扫 V（不再当普通四边形贴成一条白带）
                let r_out = (w.max(h) * 0.5).max(0.04);
                let r_in = r_out * rg.inner;
                if rg.mode == 0 {
                    let gy = (0.02 + pos[1].max(0.0) * 0.2).clamp(0.02, 0.35);
                    batch.push_ring_ground(pr, pos[0], gy, pos[2], r_in, r_out, rot, raw_uv, crop, col, rg.segs);
                } else {
                    let (c, f) = pr.pt(pos[0], pos[1], pos[2]);
                    let px = r_out * pr.ppm * f;
                    batch.push_ring_screen(c, r_in * pr.ppm * f, px, rot, raw_uv, crop, col, rg.segs);
                }
            } else if flat {
                // 贴地层：把四边形铺在地面上（近大远小，跟地面网格同一透视）
                let r = (w.max(h) * 0.5).max(0.04);
                let gy = (0.015 + pos[1].max(0.0) * 0.2).clamp(0.015, 0.35);
                let (rs, rc) = rot.sin_cos();
                let corner = |dx: f32, dz: f32| -> Pos2 {
                    let rx = dx * rc - dz * rs;
                    let rz = dx * rs + dz * rc;
                    pr.p([pos[0] + rx, gy, pos[2] + rz])
                };
                let (x0, x1) = (-r + 2.0 * r * crop[0], -r + 2.0 * r * crop[2]);
                let (z0, z1) = (-r + 2.0 * r * crop[1], -r + 2.0 * r * crop[3]);
                let pts = [
                    corner(x0, z0),
                    corner(x1, z0),
                    corner(x0, z1),
                    corner(x1, z1),
                ];
                batch.push_quad(pts, uv, col);
            } else {
                let (c, f) = pr.pt(pos[0], pos[1], pos[2]);
                let half = vec2(w * 0.5 * pr.ppm * f, h * 0.5 * pr.ppm * f);
                // 注意：这里的 uv 已经套过裁切，几何也按裁切缩到子块（不再二次裁）
                let (s, co) = rot.sin_cos();
                let ox = ((crop[0] + crop[2]) - 1.0) * half.x;
                let oy = ((crop[1] + crop[3]) - 1.0) * half.y;
                let c2 = pos2(c.x + ox * co - oy * s, c.y + ox * s + oy * co);
                batch.push_uv(c2, vec2(half.x * (crop[2] - crop[0]), half.y * (crop[3] - crop[1])), rot, uv, col);
            }
        }
        batch.flush(painter);
    }

    // ③ 第 52 轮：三套重头戏的 3D 细线补强（剑 / 光枪 / 雷击），只画一遍（pass 1）
    if pass == 1 {
        if sword_ember {
            draw_sword_ember_proxy(painter, pr, tint, gain, t);
        } else if ext.key.ends_with("/Lance4") {
            draw_lance4_proxy(painter, pr, tint, gain, t);
        } else if ext.key.ends_with("/LightningStrike") {
            draw_lightning_proxy(painter, pr, tint, gain, t);
        }
    }
}

/// 第 68 轮 · 内置程序化特效的局部包围盒（半径 r、高 h，米）。
fn builtin_effect_size(kind: usize) -> (f32, f32) {
    match kind {
        0 => (2.4, 3.6),
        1 => (2.0, 3.9),
        2 => (3.0, 2.2),
        3 => (2.2, 3.2),
        4 => (3.4, 3.0),
        5 => (2.2, 1.6),
        6 => (2.0, 2.0),
        _ => (2.2, 2.2),
    }
}

/// 第 68 轮 · 内置程序化特效没有独立材质贴图，内容拆分用「投影后的局部包围盒 + 屏幕裁剪」实现半区裁切：
/// u 对应屏幕左右、v 对应屏幕上下；外部引擎层 / 环带层仍走逐材质子矩形与弧段几何裁切。
fn builtin_crop_clip(pr: &Proj, kind: usize, crop: [f32; 4], clip: Rect) -> Rect {
    let (r, h) = builtin_effect_size(kind);
    let mut min = pos2(f32::INFINITY, f32::INFINITY);
    let mut max = pos2(f32::NEG_INFINITY, f32::NEG_INFINITY);
    let corners = [
        (-r, -0.1, -r),
        (r, -0.1, -r),
        (-r, -0.1, r),
        (r, -0.1, r),
        (-r, h, -r),
        (r, h, -r),
        (-r, h, r),
        (r, h, r),
    ];
    for &(x, y, z) in &corners {
        let q = pr.p([x, y, z]);
        min.x = min.x.min(q.x);
        min.y = min.y.min(q.y);
        max.x = max.x.max(q.x);
        max.y = max.y.max(q.y);
    }
    let cr = clamp_uv_crop(crop);
    let rect = Rect::from_min_max(
        pos2(
            min.x + (max.x - min.x) * cr[0],
            min.y + (max.y - min.y) * cr[1],
        ),
        pos2(
            min.x + (max.x - min.x) * cr[2],
            min.y + (max.y - min.y) * cr[3],
        ),
    );
    rect.intersect(clip)
}

/// 第 69 轮 · 地面互动层（光波 / 地裂）也按同一块内容拆分裁剪框裁切，避免特效切半后地面还留整圈光波。
fn draw_ground_feedback_cropped(painter: &Painter, pr: &Proj, p: &VfxParams, local: f32) {
    if uv_crop_is_full(p.uv_crop) {
        draw_ground_feedback(painter, pr, p, local);
        return;
    }
    let kind = if p.kind < 8 { p.kind } else { 0 };
    let clip = builtin_crop_clip(pr, kind, p.uv_crop, painter.clip_rect());
    let clipped = painter.with_clip_rect(clip);
    draw_ground_feedback(&clipped, pr, p, local);
}

fn draw_builtin(
    painter: &Painter,
    pr: &Proj,
    p: &VfxParams,
    t: f32,
    tex: &VfxTex,
    pass: usize,
) {
    match p.kind {
        0 => fire(painter, pr, p, t, tex, pass),
        1 => lightning(painter, pr, p, t, tex, pass),
        2 => explosion(painter, pr, p, t, tex, pass),
        3 => smoke(painter, pr, p, t, tex, pass),
        4 => snow(painter, pr, p, t, tex, pass),
        5 => magic_circle(painter, pr, p, t, tex, pass),
        6 => heal_aura(painter, pr, p, t, tex, pass),
        _ => shadow_burst(painter, pr, p, t, tex, pass),
    }
}

/// 第 79 轮 · 自定义贴图解码结果：静态图片 / 序列帧图集 = 1 帧；GIF 动图 = N 帧 + 每帧延时（秒）。
#[derive(Clone)]
struct CustomTexAsset {
    frames: Vec<TextureHandle>,
    delays: Vec<f32>,
    w: u32,
    h: u32,
}

/// 把 RGBA 像素按混合模式烘焙，并在超长边时等比缩小。返回 (宽, 高, 预乘后的 RGBA 字节)。
fn prepare_custom_pixels(img: image::RgbaImage, blend: u8, max_side: u32) -> (u32, u32, Vec<u8>) {
    let (w0, h0) = img.dimensions();
    let img = if w0.max(h0) > max_side {
        let s = max_side as f32 / w0.max(h0) as f32;
        let nw = (w0 as f32 * s).round().max(1.0) as u32;
        let nh = (h0 as f32 * s).round().max(1.0) as u32;
        image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let (w, h) = img.dimensions();
    let mut px = img.into_raw();
    if blend != 0 {
        for c in px.chunks_exact_mut(4) {
            if c[3] == 0 {
                continue;
            }
            let a = c[3] as f32 / 255.0;
            let (rgb, a2) = apply_blend([c[0], c[1], c[2]], a, blend);
            c[0] = rgb[0];
            c[1] = rgb[1];
            c[2] = rgb[2];
            c[3] = (a2.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    (w, h, px)
}

/// 第 78/79 轮 · 换贴图：取用户指定贴图的 egui 句柄（按路径 + 文件大小 + 修改时间 + 混合模式缓存）。
/// 支持 PNG / JPG / WebP / GIF / BMP / TGA：静态图 1 帧；GIF 解码全部帧 + 延时（最多 120 帧，超大按 1024 缩）；
/// 序列帧图集仍是一张图（由片段 `tex_sheet` 决定怎么切）。读不到 / 解码失败返回 None，调用方安静跳过。
fn vfx_custom_tex(ctx: &Context, path: &str, blend: u8) -> Option<CustomTexAsset> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let blend = blend & 3;
    let key = format!("{path}|{}|{mtime}|{blend}", meta.len());
    let id = Id::new("vfx_custom_override_tex_v2");
    if let Some(h) = ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<std::collections::HashMap<String, CustomTexAsset>>(id)
            .get(&key)
            .cloned()
    }) {
        return Some(h);
    }
    let bytes = std::fs::read(path).ok()?;
    let fmt = image::guess_format(&bytes).ok()?;
    let asset = if fmt == image::ImageFormat::Gif {
        use image::AnimationDecoder;
        let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&bytes)).ok()?;
        let mut frames = dec.into_frames().collect_frames().ok()?;
        if frames.is_empty() {
            return None;
        }
        frames.truncate(120);
        let mut texs = Vec::with_capacity(frames.len());
        let mut delays = Vec::with_capacity(frames.len());
        let (mut w, mut h) = (0u32, 0u32);
        for (i, f) in frames.into_iter().enumerate() {
            let (num, den) = f.delay().numer_denom_ms();
            let secs = num as f32 / den.max(1) as f32 / 1000.0;
            delays.push(if secs.is_finite() && secs > 0.005 { secs.clamp(0.01, 5.0) } else { 0.08 });
            let buf = f.into_buffer();
            let (pw, ph, px) = prepare_custom_pixels(buf, blend, 1024);
            w = pw;
            h = ph;
            let img = ColorImage::from_rgba_unmultiplied([pw as usize, ph as usize], &px);
            texs.push(ctx.load_texture(format!("vfx_custom_override_{i}"), img, TextureOptions::LINEAR));
        }
        CustomTexAsset { frames: texs, delays, w, h }
    } else {
        let img = image::load_from_memory_with_format(&bytes, fmt).ok()?.to_rgba8();
        let (w, h, px) = prepare_custom_pixels(img, blend, 2048);
        let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px);
        let handle = ctx.load_texture("vfx_custom_override", img, TextureOptions::LINEAR);
        CustomTexAsset { frames: vec![handle], delays: Vec::new(), w, h }
    };
    // 缓存上限 12 条（GIF 动图一条含多帧），超出整体清空重载
    ctx.data_mut(|d| {
        let m = d.get_temp_mut_or_default::<std::collections::HashMap<String, CustomTexAsset>>(id);
        if m.len() >= 12 {
            m.clear();
        }
        m.insert(key, asset.clone());
    });
    Some(asset)
}

/// GIF 当前应显示第几帧：按每帧延时累加，用时间对总时长取模循环。
fn gif_frame_index(delays: &[f32], t: f32) -> usize {
    if delays.len() <= 1 {
        return 0;
    }
    let total: f32 = delays.iter().sum();
    if !(total.is_finite() && total > 0.0) {
        return 0;
    }
    let mut x = t.max(0.0).rem_euclid(total);
    for (i, d) in delays.iter().enumerate() {
        if x < *d {
            return i;
        }
        x -= *d;
    }
    delays.len() - 1
}

/// 第 79 轮 · 序列帧图集：给出某时刻应显示的帧下标与它在整张图里的 UV 矩形（行优先，左上起）。
/// 配了 fps>0 才按时间推进；否则静态停在第 1 帧。
fn sheet_frame_uv(cfg: TexSheetCfg, t: f32) -> (usize, [f32; 4]) {
    let c = cfg.clamped();
    let cols = c.cols.max(1);
    let rows = c.rows.max(1);
    let count = c.frame_count().max(1);
    let idx = if c.fps > 0.0 && count > 1 {
        ((t.max(0.0) * c.fps).floor() as u32) % count
    } else {
        0
    };
    let (col, row) = (idx % cols, (idx / cols).min(rows - 1));
    let fw = 1.0 / cols as f32;
    let fh = 1.0 / rows as f32;
    let u0 = col as f32 * fw;
    let v0 = row as f32 * fh;
    (idx as usize, [u0, v0, u0 + fw, v0 + fh])
}

/// 换贴图后的默认占地尺寸（米）与是否贴地。
fn override_footprint(p: &VfxParams) -> (f32, bool) {
    if p.kind >= 8 {
        let lib = crate::vfx_lib::lib();
        if let Some(ext) = lib.effects.get(p.kind - 8) {
            if let Some(s) = &ext.sheet {
                return ((s.world * 1.15).clamp(0.6, 8.0), s.flat);
            }
            let only_flat = !ext.layers.is_empty()
                && ext.defs.len() == ext.layers.len()
                && ext.defs.iter().all(|d| d.track == 2);
            return (2.4, only_flat);
        }
    }
    (2.4, p.kind == 5)
}

/// 第 78/79 轮 · 换贴图：用用户图片替代这个片段的原材质（保留亮度和内容裁切 / 混合模式；原色不改动）。
/// 贴地类（法阵 / 地面序列帧）按地面透视铺放，其余画成面向相机、保持宽高比的立牌。
/// 支持：静态图（PNG/JPG/WebP/BMP/TGA）、GIF 动图（按帧延时）、序列帧图集（`sheet` 列×行 / 帧率）。
fn draw_custom_override(
    painter: &Painter,
    pr: &Proj,
    p: &VfxParams,
    path: &str,
    pass: usize,
    t: f32,
    sheet: TexSheetCfg,
) {
    let (extent, flat) = override_footprint(p);
    if flat {
        if pass != 0 {
            return;
        }
    } else if pass != 1 {
        return;
    }
    let gain = (p.brightness / 1.4).clamp(0.15, 2.5) * p.gain_mul.clamp(0.0, 1.0);
    if gain <= 0.001 {
        return;
    }
    let Some(asset) = vfx_custom_tex(painter.ctx(), path, p.blend) else {
        return;
    };
    if asset.frames.is_empty() {
        return;
    }
    let cfg = sheet.clamped();
    // 选当前帧：GIF 动图 > 序列帧图集 > 静态整张
    let (tex, fw, fh, frame_uv) = if asset.frames.len() > 1 {
        let idx = gif_frame_index(&asset.delays, t).min(asset.frames.len() - 1);
        (&asset.frames[idx], asset.w as f32, asset.h as f32, [0.0, 0.0, 1.0, 1.0])
    } else if cfg.is_sheet() {
        let (_, uv) = sheet_frame_uv(cfg, t);
        (
            &asset.frames[0],
            asset.w as f32 / cfg.cols.max(1) as f32,
            asset.h as f32 / cfg.rows.max(1) as f32,
            uv,
        )
    } else {
        (&asset.frames[0], asset.w as f32, asset.h as f32, [0.0, 0.0, 1.0, 1.0])
    };
    let aspect = (fw / fh.max(1.0)).clamp(0.05, 20.0);
    let crop = clamp_uv_crop(p.uv_crop);
    let col = col_plain([255, 255, 255], gain.clamp(0.0, 1.0));
    let mut batch = Batch::new(tex);
    if flat {
        let r = (extent * 0.5).max(0.06);
        let (hx, hz) = if aspect >= 1.0 {
            (r, r / aspect)
        } else {
            (r * aspect, r)
        };
        let (x0, x1) = (-hx + 2.0 * hx * crop[0], -hx + 2.0 * hx * crop[2]);
        let (z0, z1) = (-hz + 2.0 * hz * crop[1], -hz + 2.0 * hz * crop[3]);
        let corner = |dx: f32, dz: f32| pr.p([dx, 0.025, dz]);
        let pts = [
            corner(x0, z0),
            corner(x1, z0),
            corner(x0, z1),
            corner(x1, z1),
        ];
        batch.push_quad(pts, apply_uv_crop(frame_uv, crop), col);
    } else {
        let cy = (extent * 0.42).clamp(0.65, 1.45);
        let (c, f) = pr.pt(0.0, cy, 0.0);
        let max_half = (extent * 0.5 * pr.ppm * f).max(4.0);
        let mut half_h = max_half;
        let mut half_w = half_h * aspect;
        if half_w > max_half {
            half_h *= max_half / half_w;
            half_w = max_half;
        }
        batch.push_uv_crop(c, vec2(half_w, half_h), 0.0, frame_uv, crop, col);
    }
    batch.flush(painter);
}

#[allow(clippy::too_many_arguments)]
fn draw_effect(
    painter: &Painter,
    pr: &Proj,
    p: &VfxParams,
    t: f32,
    tex: &VfxTex,
    pass: usize,
    tex_override: &str,
    tex_sheet: TexSheetCfg,
) {
    // 这一层的材质混合：离开函数（正常返回或提前 return）自动还原
    let _blend = BlendGuard::set(p.blend);
    // 片段自己的「位置 + 缩放」：整套配方（光效 / 粒子 / 法阵）一起平移放大
    let epr = pr.with_effect(p);
    let pr = &epr;
    if !tex_override.is_empty() {
        draw_custom_override(painter, pr, p, tex_override, pass, t, tex_sheet);
        return;
    }
    if p.kind >= 8 {
        draw_external(painter, pr, p, t, pass);
        return;
    }
    if !uv_crop_is_full(p.uv_crop) {
        let clip = builtin_crop_clip(pr, p.kind, p.uv_crop, painter.clip_rect());
        let clipped = painter.with_clip_rect(clip);
        draw_builtin(&clipped, pr, p, t, tex, pass);
        return;
    }
    draw_builtin(painter, pr, p, t, tex, pass);
}

// ── 0 · 火焰 ──────────────────────────────────────────────────────
fn fire(painter: &Painter, pr: &Proj, p: &VfxParams, t: f32, tex: &VfxTex, pass: usize) {
    let base = p.graded();
    let hot = p.hi_color(mix3(base, [255, 250, 235], 0.75));
    let deep = mix3(base, [120, 26, 8], 0.72);
    let smoke_c = [64, 50, 42];
    let gain = (p.brightness / 1.4).clamp(0.55, 1.55) * p.gain_mul.clamp(0.0, 1.0);
    let life = p.lifetime.clamp(0.25, 3.0);
    let live = p.live_count();
    let rad = (0.28 + p.radius * 1.1).clamp(0.3, 1.9);
    let height = ((1.15 + p.speed_p * 0.5) * (1.0 - (p.gravity + 0.4) * 0.10).clamp(0.72, 1.35))
        .clamp(1.0, 3.6);
    let turb = (p.turbulence + p.noise * 0.55).clamp(0.0, 3.2);
    let flick = 0.82 + 0.18 * (t * 11.0).sin() * (t * 7.3).cos();

    if pass == 0 {
        // 0 · 高处烟柱（在主体后面）
        if p.has_layer(0) {
            let mut list = Vec::new();
            let n = cnt(live, pr.mini, 0.30, 8, 26);
            for i in 0..n {
                let h1 = hash_u(i as u32 * 7 + 11);
                let h2 = hash_u(i as u32 * 13 + 29);
                let ph = frac(t / (life * 1.6) + i as f32 * 0.618 + h1 * 0.25);
                let ang = i as f32 * 2.399 + ph * 2.0 + t * 0.25;
                let rr = rad * (0.25 + 0.55 * h2) * (0.7 + 0.5 * ph);
                let (sx, sz) = shape_xz(p.shape, ang, rr, 0.9);
                let x = sx;
                let z = sz;
                let y = height * (0.62 + ph * 0.58);
                let size = (0.34 + 0.34 * h1) * (0.65 + 0.8 * ph);
                let env = (std::f32::consts::PI * ph.min(1.0)).sin().powf(0.7);
                let c = mix3(smoke_c, [26, 20, 18], ph * 0.65);
                list.push((
                    z,
                    x,
                    y,
                    size,
                    (i % 4),
                    h1 * 6.28 + t * (0.2 + 0.3 * h2),
                    col_a(c, env * 0.30 * gain),
                ));
            }
            list.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut sp = Sprites::new(tex);
            for (z, x, y, size, var, rot, c) in list {
                let (pos, f) = pr.pt(x, y, z);
                sp.puff_s(pos, size * pr.ppm * f, rot, c, var);
            }
            sp.emit(painter);
        }

        // 1 · 地面 / 体积光晕
        if p.has_layer(1) {
            let mut sp = Sprites::new(tex);
            let (gc, _) = pr.pt(0.0, 0.05, 0.0);
            sp.glow_s(
                gc,
                rad * pr.ppm * 3.0,
                rad * pr.ppm * 0.95,
                col_a(base, 0.18 * gain * flick),
            );
            let (core, _) = pr.pt(0.0, 0.45, 0.0);
            sp.glow_s(
                core,
                rad * pr.ppm * 1.7,
                height * pr.ppm * 0.52,
                col_a(base, 0.13 * gain),
            );
            sp.emit(painter);
        }
        return;
    }

    // 2 · 火焰主体：向上卷的 fbm 烟团（白热 → 橙 → 红 → 暗烟）
    if p.has_layer(2) {
        let n_body = cnt(live, pr.mini, 0.62, 26, 88);
        let mut body = Vec::new();
        for i in 0..n_body {
            let h1 = hash_u(i as u32 * 3 + 1);
            let h2 = hash_u(i as u32 * 5 + 2);
            let h3 = hash_u(i as u32 * 9 + 3);
            let ph = frac(t * 1.05 / life + i as f32 * 0.618_034 + h1 * 0.17);
            let ang = i as f32 * 2.399_96 + ph * 2.3 + t * (0.5 + 0.4 * h2);
            let width_env = (std::f32::consts::PI * (0.12 + 0.88 * ph)).sin().max(0.0);
            let rr = rad * (0.25 + 0.85 * width_env.powf(0.7)) * (0.5 + 0.5 * h3);
            let wob = (t * 2.6 + ph * 5.0 + h1 * 6.28).sin() * turb * 0.16 * (0.3 + ph);
            let (bx, bz) = shape_xz(p.shape, ang, rr, 0.75);
            let x = bx + wob;
            let z = bz;
            let y = 0.10 + ph.powf(0.82) * height;
            let size = p.size.max(0.07) * (2.2 + 2.1 * width_env) * (0.75 + 0.55 * h3);
            let env = smoothstep(0.0, 0.10, ph) * (1.0 - smoothstep(0.55, 1.0, ph));
            let c = if ph < 0.16 {
                mix3(hot, [255, 255, 250], 0.3)
            } else if ph < 0.42 {
                mix3(hot, base, (ph - 0.16) / 0.26)
            } else if ph < 0.74 {
                mix3(base, deep, (ph - 0.42) / 0.32)
            } else {
                mix3(deep, smoke_c, (ph - 0.74) / 0.26 * 0.85)
            };
            let var = (i as u32 * 7 + 3) as usize % 4;
            let rot = h1 * 6.28 + t * (0.35 + 0.5 * h2) * if i % 2 == 0 { 1.0 } else { -1.0 };
            body.push((z, x, y, size, var, rot, col_a(c, env * 0.62 * gain)));
        }
        body.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sp = Sprites::new(tex);
        for (z, x, y, size, var, rot, c) in body {
            let (pos, f) = pr.pt(x, y, z);
            sp.puff_s(pos, size * pr.ppm * f, rot, c, var);
        }
        sp.emit(painter);
    }

    // 3 · 白热内核
    if p.has_layer(3) {
        let n_core = cnt(live, pr.mini, 0.30, 12, 40);
        let mut core_list = Vec::new();
        for i in 0..n_core {
            let h1 = hash_u(i as u32 * 11 + 5);
            let h2 = hash_u(i as u32 * 17 + 7);
            let ph = frac(t * 1.35 / life + i as f32 * 0.618 + h1 * 0.21);
            let ang = i as f32 * 2.399 + ph * 3.1 + t * 1.2;
            let rr = rad * (0.12 + 0.42 * (std::f32::consts::PI * ph).sin().max(0.0)) * (0.45 + 0.55 * h2);
            let (bx, bz) = shape_xz(p.shape, ang, rr, 0.6);
            let x = bx;
            let z = bz;
            let y = 0.08 + ph * height * 0.62;
            let size = p.size.max(0.07) * (1.15 + 1.0 * (1.0 - ph)) * (0.75 + 0.4 * h1);
            let env = smoothstep(0.0, 0.12, ph) * (1.0 - smoothstep(0.45, 0.95, ph));
            let c = mix3([255, 252, 238], hot, ph);
            core_list.push((
                z,
                x,
                y,
                size,
                i % 4,
                h1 * 6.28 + t,
                col_a(c, env * 0.52 * gain),
            ));
        }
        core_list.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sp = Sprites::new(tex);
        for (z, x, y, size, var, rot, c) in core_list {
            let (pos, f) = pr.pt(x, y, z);
            sp.puff_s(pos, size * pr.ppm * f, rot, c, var);
        }
        sp.emit(painter);
    }

    // 4 · 火舌（拖尾）+ 5 · 火星
    let mut sp = Sprites::new(tex);
    if p.has_layer(4) {
        let n_tongue = cnt(live, pr.mini, 0.95, 36, 120);
    for i in 0..n_tongue {
        let h1 = hash_u(i as u32 * 19 + 5);
        let h2 = hash_u(i as u32 * 23 + 7);
        let ph = frac(t * (1.15 + 0.5 * h1) / life + i as f32 * 0.618 + h2 * 0.2);
        let ang = i as f32 * 2.399 + ph * 2.8 + t * 0.8;
        let rr = rad * (0.16 + 0.62 * (std::f32::consts::PI * ph).sin().max(0.0)) * (0.35 + 0.65 * h2);
        let wob = (t * 4.2 + ph * 8.0 + h1 * 6.28).sin() * turb * 0.18;
        let (tx, tz) = shape_xz(p.shape, ang, rr, 0.65);
        let x = tx + wob;
        let z = tz;
        let y = 0.05 + ph * height * 1.05;
        let (head, f) = pr.pt(x, y, z);
        let (tx0, tz0) = shape_xz(p.shape, ang, rr * 0.9, 0.65);
        let (prev, _) = pr.pt(tx0 + wob, (y - 0.06).max(0.0), tz0);
        let dir = (head - prev).normalized();
        let len = (0.24 + 0.34 * h1) * pr.ppm * f * (0.6 + p.speed_p * 0.15);
        let w = ((0.035 + 0.035 * h2) * pr.ppm * f).max(1.0);
        let env = (std::f32::consts::PI * ph).sin().powf(0.55);
        let c = if ph < 0.45 {
            mix3([255, 252, 235], base, ph / 0.45)
        } else {
            mix3(base, deep, (ph - 0.45) / 0.55)
        };
        sp.streak_s(head, dir, len, w, col_a(c, env * 0.62 * gain));
        }
    }
    if p.has_layer(5) {
    let n_ember = cnt(live, pr.mini, 0.45, 18, 60);
    for i in 0..n_ember {
        let h1 = hash_u(i as u32 * 31 + 9);
        let h2 = hash_u(i as u32 * 37 + 4);
        let ph = frac(t * (1.3 + h1) / life + i as f32 * 0.618 + h2);
        let ang = h1 * 6.28 + t * (0.5 + h2) * 1.4;
        let rr = rad * (0.35 + 0.9 * h2) * (0.5 + 0.7 * ph);
        let (ex0, ez0) = shape_xz(p.shape, ang, rr, 0.8);
        let x = ex0 + (t * 5.0 + h1 * 8.0).sin() * (0.06 + 0.14 * turb);
        let z = ez0;
        let y = 0.1 + ph * height * (1.05 + 0.3 * h2);
        let (pos, f) = pr.pt(x, y, z);
        let tw = 0.55 + 0.45 * (t * 17.0 + h1 * 30.0).sin();
        let env = smoothstep(0.0, 0.1, ph) * (1.0 - smoothstep(0.6, 1.0, ph));
        let (prev, _) = pr.pt(x * 0.94, y - 0.05, z * 0.94);
        let dir = (pos - prev).normalized();
        let w = ((0.024 + 0.02 * h2) * pr.ppm * f).max(0.9);
        sp.streak_s(
            pos,
            dir,
            (0.12 + 0.22 * h2) * pr.ppm * f,
            w,
            col_a(mix3(hot, base, 0.35), env * tw * 0.85 * gain),
        );
        sp.glow_s(
            pos,
            w * 2.6,
            w * 2.6,
            col_a(mix3(hot, [255, 255, 255], 0.35), env * tw * 0.55 * gain),
        );
    }
    }
    sp.emit(painter);

    // 6 · 根部炽白核心 + 7 · 地面火环
    if p.has_layer(6) {
        let mut sp = Sprites::new(tex);
        let (base_pt, f) = pr.pt(0.0, 0.28, 0.0);
        sp.glow_s(
            base_pt,
            rad * pr.ppm * 1.35 * f,
            rad * pr.ppm * 1.15 * f,
            col_a(hot, 0.28 * gain * flick),
        );
        sp.glow_s(
            base_pt,
            rad * pr.ppm * 0.55 * f,
            rad * pr.ppm * 0.55 * f,
            col_a([255, 250, 232], 0.38 * gain * flick),
        );
        sp.emit(painter);
    }
    if p.has_layer(7) {
        let pts = floor_points(pr, 0.0, 0.0, rad * 1.28, 0.01, 40);
        glow_poly(painter, &pts, true, (1.4 * pr.lw()).max(0.8), base, 0.55 * gain * flick);
        let pts2 = floor_points(pr, 0.0, 0.0, rad * 0.85, 0.012, 32);
        glow_poly(painter, &pts2, true, (1.0 * pr.lw()).max(0.7), hot, 0.42 * gain * flick);
    }
}

// ── 1 · 雷电 ──────────────────────────────────────────────────────
fn lightning(painter: &Painter, pr: &Proj, p: &VfxParams, t: f32, tex: &VfxTex, pass: usize) {
    let base = p.graded();
    let hot = p.hi_color(mix3(base, [255, 252, 240], 0.5));
    let electric = mix3([140, 165, 255], base, 0.24);
    let gain = (p.brightness / 1.4).clamp(0.55, 1.55) * p.gain_mul.clamp(0.0, 1.0);
    let life = p.lifetime.clamp(0.25, 3.0);
    let live = p.live_count();

    if pass == 0 {
        // 0 · 风暴云层
        if p.has_layer(0) {
            let mut list = Vec::new();
            let n = cnt(live, pr.mini, 0.36, 8, 22);
            for i in 0..n {
                let h1 = hash_u(i as u32 * 41 + 3);
                let h2 = hash_u(i as u32 * 43 + 7);
                let x = (h1 - 0.5) * 3.6 + (t * 0.08 + i as f32).sin() * 0.12;
                let z = -0.8 + h2 * 0.5;
                let y = 3.05 + 0.25 * (i % 3) as f32;
                let size = 0.6 + 0.45 * h2;
                let c = mix3([42, 48, 78], [72, 72, 96], h1);
                list.push((z, x, y, size, (i % 4), t * 0.04 + h1 * 6.0, col_a(c, 0.30 * gain.max(0.35))));
            }
            list.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut sp = Sprites::new(tex);
            for (z, x, y, size, var, rot, c) in list {
                let (pos, f) = pr.pt(x, y, z);
                sp.puff_s(pos, size * pr.ppm * f, rot, c, var);
            }
            sp.emit(painter);
        }
        // 1 · 云层电光 + 地面电光
        if p.has_layer(1) {
            let mut sp = Sprites::new(tex);
            let (top, _) = pr.pt(0.0, 3.3, -0.6);
            sp.glow_s(top, 2.6 * pr.ppm, 1.1 * pr.ppm, col_a(mix3(base, [110, 150, 255], 0.55), 0.16 * gain));
            let (gc, _) = pr.pt(0.0, 0.02, 0.0);
            sp.glow_s(gc, 2.0 * pr.ppm, 0.55 * pr.ppm, col_a(electric, 0.10 * gain));
            sp.emit(painter);
        }
        return;
    }

    let frame = (t * (11.0 + p.noise * 9.0)).floor() as u32;
    let frac_t = t * (11.0 + p.noise * 9.0) - frame as f32;
    let flash = (0.58 + 0.42 * hash_u(frame.wrapping_mul(131).wrapping_add(7))) * (1.0 - 0.28 * frac_t);
    let n_bolt = if pr.mini { 2 } else { 3 };
    let mut sp = Sprites::new(tex);

    for k in 0..n_bolt {
        let mut rng = Rng::new(frame.wrapping_mul(977).wrapping_add(k as u32 * 131 + 11));
        let (mut tx, mut tz, top_x) = match k {
            0 => (0.05 + rng.range(-0.35, 0.35), 0.05, rng.range(-0.3, 0.3)),
            1 => (-0.85 + rng.range(-0.3, 0.3), rng.range(-0.3, 0.4), rng.range(-0.4, 0.0)),
            _ => (0.95 + rng.range(-0.3, 0.3), rng.range(-0.2, 0.5), rng.range(0.2, 0.7)),
        };
        // 发射器形状：锥体收束 / 盒体方阵 / 圆环围一圈
        match p.shape % 4 {
            1 => {
                tx *= 0.52;
                tz *= 0.52;
            }
            2 => {
                // 盒体：左右 + 后中各一条，排成方阵
                tx = [-0.85f32, 0.85, 0.0][k % 3] + rng.range(-0.07, 0.07);
                tz = [0.06f32, 0.06, -0.28][k % 3];
            }
            3 => {
                let a = k as f32 * 2.094 + 0.6;
                tx = a.cos() * 1.05;
                tz = a.sin() * 0.55;
            }
            _ => {}
        }
        let top = pr.p([top_x, 3.75, -0.7]);
        let end = pr.p([tx, 0.05, tz]);
        let pts = jagged(top, end, frame.wrapping_mul(37).wrapping_add(k as u32 * 911 + 5), 4, 0.21);
        let w = ((1.75 + p.size * 4.2) * pr.lw() * (1.0 - 0.12 * k as f32)).max(1.0);
        let br = if k == 0 { 1.0 } else { 0.58 + 0.25 * (1.0 - frac_t) };
        // 2 · 落雷主干 + 主干光晕
        if p.has_layer(2) {
            draw_bolt(painter, &pts, w, electric, br * flash * gain);

            // 闪电主干上的柔光晕（Sprite 光斑叠加，像屏幕泛光）
            for (j, pt) in pts.iter().enumerate() {
                if j % 4 == 0 || j == pts.len() - 1 {
                    sp.glow_s(
                        *pt,
                        (18.0 + 16.0 * hash_u(j as u32 * 17 + k as u32 * 7)) * pr.lw(),
                        (18.0 + 16.0 * hash_u(j as u32 * 17 + k as u32 * 7)) * pr.lw(),
                        col_a(electric, 0.10 * br * flash * gain),
                    );
                }
            }
        }

        // 3 · 分支：只从主干中段向斜下方分叉，避免乱成一张网
        if p.has_layer(3) {
            let nb = if k == 0 { if pr.mini { 1 } else { 3 } } else if pr.mini { 0 } else { 1 };
            for b in 0..nb {
                let span = (pts.len() / 3).max(2);
                let idx = (pts.len() / 4 + (rng.next_u32() as usize % span)).min(pts.len() - 2);
                let p0 = pts[idx];
                let sgn = if (b + k as usize) % 2 == 0 { -1.0 } else { 1.0 };
                let dir = vec2(sgn * rng.range(0.32, 0.82), rng.range(0.45, 1.0)).normalized();
                let len = ((end - top).length() * rng.range(0.12, 0.24)).max(12.0);
                let bpts = jagged(
                    p0,
                    p0 + dir * len,
                    frame.wrapping_mul(53).wrapping_add(k as u32 * 17 + b as u32 * 7 + idx as u32),
                    2,
                    0.28,
                );
                draw_bolt(painter, &bpts, w * 0.48, mix3(electric, [170, 195, 255], 0.3), br * flash * 0.72 * gain);
            }
        }

        // 4 · 落点闪光
        let imp = pr.p([tx, 0.03, tz]);
        if p.has_layer(4) {
            sp.flare_s(
                imp,
                0.55 * pr.ppm * (0.7 + 0.55 * flash),
                0.2 + t * 0.5 + k as f32,
                col_a(hot, 0.85 * flash * gain),
            );
            sp.glow_s(imp, 0.95 * pr.ppm, 0.34 * pr.ppm, col_a(base, 0.34 * flash * gain));
        }
        // 5 · 落点光环
        if p.has_layer(5) {
            let ring = floor_points(pr, tx, tz, 0.18 + 0.58 * frac_t, 0.014, 32);
            glow_poly(painter, &ring, true, (1.7 * pr.lw()).max(0.8), hot, 0.7 * flash * gain);
        }

        // 6 · 落点电火花
        if p.has_layer(6) {
            let ns = if pr.mini { 6 } else { 16 };
            for s in 0..ns {
                let mut sr = Rng::new(frame.wrapping_mul(71).wrapping_add(s * 13 + k as u32 * 97));
                let ang = sr.range(0.0, std::f32::consts::TAU);
                let spd = sr.range(0.7, 2.0) * (0.4 + p.speed_p * 0.15);
                let ph = frac(t * 3.0 + s as f32 * 0.618 + sr.f());
                let hgt = 0.15 + 0.4 * sr.f();
                let x = tx + ang.cos() * spd * ph * 0.55;
                let z = tz + ang.sin() * spd * ph * 0.55;
                let y = 0.03 + hgt * ph - (0.22 + p.gravity.abs() * 0.03) * ph * ph;
                let (hp, hf) = pr.pt(x, y, z);
                let ph0 = (ph - 0.09).max(0.0);
                let (pp, _) = pr.pt(
                    tx + ang.cos() * spd * ph0 * 0.55,
                    0.03 + hgt * ph0 - (0.22 + p.gravity.abs() * 0.03) * ph0 * ph0,
                    tz + ang.sin() * spd * ph0 * 0.55,
                );
                let dir = (hp - pp).normalized();
                let env = (1.0 - ph).clamp(0.0, 1.0) * flash;
                sp.streak_s(
                    hp,
                    dir,
                    (0.10 + 0.2 * sr.f()) * pr.ppm * hf,
                    ((0.024 + 0.018 * sr.f()) * pr.ppm * hf).max(0.9),
                    col_a(hot, env * 0.9 * gain),
                );
                sp.glow_s(hp, 2.4, 2.4, col_a(hot, env * 0.7 * gain));
            }
        }
    }

    // 7 · 绕身的电弧
    if p.has_layer(7) {
        for a in 0..(if pr.mini { 2 } else { 3 }) {
            let seed = frame.wrapping_mul(211).wrapping_add(a * 47 + 3);
            let mut rng = Rng::new(seed);
            let a0 = rng.range(0.0, std::f32::consts::TAU);
            let span = rng.range(0.7, 1.5);
            let mut pts = Vec::new();
            for j in 0..=7 {
                let an = a0 + span * j as f32 / 7.0;
                let rr = 0.55 + 0.25 * rng.f() + 0.07 * p.turbulence.clamp(0.0, 3.0);
                let y = 0.85 + rng.range(-0.08, 0.35) + 0.16 * ((j as f32 / 7.0) * std::f32::consts::PI).sin();
                pts.push(pr.p([an.cos() * rr, y, an.sin() * rr * 0.8]));
            }
            glow_poly(painter, &pts, false, (1.35 * pr.lw()).max(0.75), electric, 0.72 * flash * gain);
        }
    }

    // 8 · 漂浮电光尘
    if p.has_layer(8) {
        for i in 0..cnt(live, pr.mini, 0.5, 18, 54) {
            let h1 = hash_u(i as u32 * 29 + 1);
            let h2 = hash_u(i as u32 * 31 + 3);
            let ph = frac(t * 1.4 / life + i as f32 * 0.618);
            let ang = i as f32 * 2.399 + t * 0.8;
            let rr = 0.5 + 0.65 * h2;
            let (lx, lz) = shape_xz(p.shape, ang, rr, 0.8);
            let (pos, f) = pr.pt(lx, 0.1 + 1.9 * ph, lz);
            let tw = 0.5 + 0.5 * (t * 9.0 + h1 * 20.0).sin();
            let env = (std::f32::consts::PI * ph).sin().powf(0.6);
            let sz = ((0.03 + 0.035 * h1) * pr.ppm * f).max(1.0);
            sp.glow_s(pos, sz * 3.0, sz * 3.0, col_a(electric, 0.30 * env * tw * gain));
            sp.glow_s(pos, sz, sz, col_a(hot, 0.80 * env * tw * gain));
        }
    }
    sp.emit(painter);
}

// ── 2 · 爆炸 ──────────────────────────────────────────────────────
fn explosion(painter: &Painter, pr: &Proj, p: &VfxParams, t: f32, tex: &VfxTex, pass: usize) {
    let dur = p.dur.max(0.25);
    let u = (t / dur).clamp(0.0, 1.0);
    let base = p.graded();
    let hot = p.hi_color(mix3(base, [255, 250, 232], 0.55));
    let deep = mix3(base, [100, 24, 8], 0.78);
    let smoke_c = [58, 48, 42];
    let gain = (p.brightness / 1.4).clamp(0.55, 1.55) * p.gain_mul.clamp(0.0, 1.0);
    let live = p.live_count();
    let r0 = (0.55 + p.radius * 1.4).clamp(0.65, 2.2);
    let ex = 1.0 - (-u * 5.5).exp();
    let fl = (1.0 - u).clamp(0.0, 1.0);

    if pass == 0 {
        // 0 · 地面火光
        let (c, _) = pr.pt(0.0, 0.01, 0.0);
        if p.has_layer(0) {
            let mut sp = Sprites::new(tex);
            sp.glow_s(
                c,
                r0 * pr.ppm * (1.6 + 1.9 * ex),
                r0 * pr.ppm * (0.55 + 0.6 * ex),
                col_a(base, 0.21 * gain * fl.powf(1.3)),
            );
            sp.glow_s(
                c,
                r0 * pr.ppm * 0.9,
                r0 * pr.ppm * 0.32,
                col_a(hot, 0.16 * gain * fl.powf(2.0)),
            );
            sp.emit(painter);
        }
        // 1 · 地面冲击环
        if p.has_layer(1) {
            for k in 0..2 {
                let phase = if k == 0 { 0.0 } else { 0.16 };
                let uu = ((u - phase).max(0.0) / (1.0 - phase)).clamp(0.0, 1.0);
                if uu > 0.001 && uu < 0.999 {
                    let rr = r0 * (0.55 + 2.0 * ease_out(uu));
                    let pts = floor_points(pr, 0.0, 0.0, rr, 0.012, 56);
                    glow_poly(
                        painter,
                        &pts,
                        true,
                        (1.25 * pr.lw()).max(0.75),
                        if k == 0 { hot } else { base },
                        (1.0 - uu).powf(1.6) * 0.30 * gain,
                    );
                }
            }
        }
        // 2 · 地面裂纹
        if p.has_layer(2) {
            for i in 0..10 {
                let ang = i as f32 / 10.0 * std::f32::consts::TAU + hash_u(i * 13 + 5) * 0.4;
                let outer = r0 * (0.5 + 1.55 * ex) * (0.7 + 0.3 * hash_u(i * 7 + 3));
                let mut pts = Vec::new();
                for j in 0..5 {
                    let t01 = j as f32 / 4.0;
                    let rr = outer * t01;
                    let zig = (hash_u(i as u32 * 31 + j as u32 * 7 + 11) - 0.5) * 0.22 * outer * (1.0 - t01 * 0.4);
                    let a = ang + zig / rr.max(0.2);
                    pts.push(pr.p([a.cos() * rr, 0.014, a.sin() * rr]));
                }
                glow_poly(painter, &pts, false, (1.2 * pr.lw()).max(0.7), deep, fl.powf(1.4) * 0.65 * gain);
            }
        }
        return;
    }

    // 3 · 烟团（先画，在火球后面）
    if p.has_layer(3) {
        let n_sm = cnt(live, pr.mini, 0.38, 14, 42);
        let mut sm = Vec::new();
        for i in 0..n_sm {
            let mut rng = Rng::new(i as u32 * 131 + 77);
            let ang = rng.range(0.0, std::f32::consts::TAU);
            let dist = r0 * (0.5 + 0.9 * rng.f()) * ex;
            let su = smoothstep(0.05, 0.34, u);
            let dist_s = dist * (0.8 + 0.5 * su);
            let (sx, sz) = shape_xz(p.shape, ang, dist_s * 0.82, 0.7);
            let x = sx;
            let z = sz;
            let y = (0.55 + rng.range(0.0, 0.9)) * su + 0.18 * u;
            let size = (0.30 + 0.40 * rng.f()) * (0.55 + 1.0 * su);
            let rot = rng.range(0.0, 6.28) + t * 0.25 * rng.signed();
            let alph = su * (1.0 - smoothstep(0.55, 1.0, u)) * 0.32 * gain;
            let c = mix3(smoke_c, [30, 25, 23], rng.f() * 0.6);
            sm.push((z, x, y, size, i % 4, rot, col_a(c, alph)));
        }
        sm.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sp = Sprites::new(tex);
        for (z, x, y, size, var, rot, c) in sm {
            let (pos, f) = pr.pt(x, y, z);
            sp.puff_s(pos, size * pr.ppm * f, rot, c, var);
        }
        sp.emit(painter);
    }

    // 4 · 火球
    if p.has_layer(4) {
        let n_f = cnt(live, pr.mini, 0.95, 36, 110);
        let mut fb = Vec::new();
        for i in 0..n_f {
            let mut rng = Rng::new(i as u32 * 197 + 31);
            let ang = rng.range(0.0, std::f32::consts::TAU);
            let up = rng.range(-0.35, 1.0);
            let h = rng.range(0.45, 1.0);
            let horiz = (1.0 - up * up).max(0.0).sqrt();
            let dist = r0 * (0.25 + 1.15 * h) * ex;
            let turb = (p.turbulence + p.noise * 0.5).clamp(0.0, 3.2);
            let wob = (t * 3.0 + rng.range(0.0, 6.28)).sin() * turb * 0.12 * u;
            let (fx, fz) = shape_xz(p.shape, ang, horiz * dist, 0.75);
            let x = fx + wob;
            let z = fz;
            let y = 0.65 + up * 0.65 * r0 * 1.15 * ex + 0.15 + 0.35 * u
                + (t * 3.1 + i as f32).sin() * turb * 0.05;
            let size = p.size.max(0.08) * (1.8 + 2.3 * ex) * (0.58 + 0.58 * h);
            let c = if u < 0.05 {
                mix3([255, 250, 232], hot, u / 0.05)
            } else if u < 0.19 {
                mix3(hot, base, (u - 0.05) / 0.14)
            } else if u < 0.58 {
                mix3(base, deep, (u - 0.19) / 0.39)
            } else {
                mix3(deep, smoke_c, (u - 0.58) / 0.34)
            };
            let env = smoothstep(0.0, 0.04, u) * (1.0 - smoothstep(0.35, 0.95, u));
            let rot = rng.range(0.0, 6.28) + t * (0.6 + 0.9 * rng.f()) * rng.signed();
            fb.push((z, x, y, size, i % 4, rot, col_a(c, env * 0.31 * gain)));
        }
        fb.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sp = Sprites::new(tex);
        for (z, x, y, size, var, rot, c) in fb {
            let (pos, f) = pr.pt(x, y, z);
            sp.puff_s(pos, size * pr.ppm * f, rot, c, var);
        }
        sp.emit(painter);
    }

    // 5 · 火球前层的暗烟/焦烟团：给爆炸外壳压出层次，不让中心糊成一片白
    if p.has_layer(5) {
        let n_front = cnt(live, pr.mini, 0.25, 8, 24);
        let mut front = Vec::new();
        for i in 0..n_front {
            let mut rng = Rng::new(i as u32 * 269 + 41);
            let ang = rng.range(0.0, std::f32::consts::TAU);
            let rr = r0 * (0.55 + 0.65 * rng.f()) * ex;
            let (fx, fz) = shape_xz(p.shape, ang, rr, 0.8);
            let y = 0.35 + rng.range(0.1, 1.0) * (0.4 + 0.6 * ex) + 0.25 * u;
            let size = (0.24 + 0.28 * rng.f()) * (0.55 + 0.75 * ex);
            let rot = rng.range(0.0, 6.28) + t * 0.35 * rng.signed();
            let env = smoothstep(0.02, 0.12, u) * (1.0 - smoothstep(0.55, 1.0, u));
            let c = mix3([52, 42, 36], [26, 22, 20], rng.f() * 0.7);
            front.push((fz, fx, y, size, i % 4, rot, col_a(c, env * 0.36 * gain)));
        }
        front.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sp = Sprites::new(tex);
        for (z, x, y, size, var, rot, c) in front {
            let (pos, f) = pr.pt(x, y, z);
            sp.puff_s(pos, size * pr.ppm * f, rot, c, var);
        }
        sp.emit(painter);
    }

    // 6 · 飞溅火花 + 7 · 余烬 + 8 · 闪光核心
    let mut sp = Sprites::new(tex);
    if p.has_layer(6) {
    let n_sp = cnt(live, pr.mini, 0.9, 30, 120);
    for i in 0..n_sp {
        let mut rng = Rng::new(i as u32 * 251 + 13);
        let ang = rng.range(0.0, std::f32::consts::TAU);
        let up = rng.range(-0.15, 1.0);
        let h = rng.range(0.4, 1.0);
        let horiz = (1.0 - up * up).max(0.0).sqrt();
        let speed = p.speed_p.max(1.0) * rng.range(0.7, 1.35);
        let dist = speed * 0.42 * u + r0 * 0.2 * ex;
        let g = (p.gravity.abs() + 0.6) * 0.35;
        let (sx, sz) = shape_xz(p.shape, ang, horiz * dist, 0.8);
        let x = sx;
        let z = sz;
        let y = 0.78 + up * dist * 0.85 - g * u * u;
        let (pos, f) = pr.pt(x, y, z);
        let (px0, pz0) = shape_xz(p.shape, ang, horiz * dist * 0.86, 0.8);
        let (prev, _) = pr.pt(
            px0,
            0.78 + up * dist * 0.85 * 0.86 - g * ((u - 0.08).max(0.0)).powi(2),
            pz0,
        );
        let dir = (pos - prev).normalized();
        let env = fl.powf(1.4);
        let tw = 0.65 + 0.35 * (t * 23.0 + i as f32 * 2.1).sin();
        let len = (0.16 + 0.42 * p.trail.clamp(0.0, 1.0) + 0.25 * h) * pr.ppm * f * (0.6 + u);
        let w = ((0.028 + 0.022 * h) * pr.ppm * f).max(1.0);
        let c = if u < 0.08 {
            mix3([255, 255, 245], hot, (u / 0.08).clamp(0.0, 1.0))
        } else {
            mix3(hot, base, ((u - 0.08) / 0.45).clamp(0.0, 1.0))
        };
        sp.streak_s(pos, dir, len, w, col_a(c, env * tw * 0.72 * gain));
        sp.glow_s(pos, w * 2.6, w * 2.6, col_a(c, env * tw * 0.30 * gain));
    }
    }
    if p.has_layer(7) {
    for i in 0..cnt(live, pr.mini, 0.25, 10, 32) {
        let mut rng = Rng::new(i as u32 * 61 + 9);
        let ang = rng.range(0.0, std::f32::consts::TAU);
        let rr = r0 * rng.range(0.3, 1.3) * (0.3 + 0.7 * ex);
        let ph = frac(u * 1.6 + rng.f());
        let (ex0, ez0) = shape_xz(p.shape, ang, rr, 0.8);
        let y = 0.25 + ph * 1.7 * rng.range(0.6, 1.2);
        let (pos, f) = pr.pt(ex0, y, ez0);
        let env = (std::f32::consts::PI * ph).sin().powf(0.7) * fl.powf(0.6);
        let tw = 0.55 + 0.45 * (t * 19.0 + i as f32).sin();
        let sz = ((0.022 + 0.02 * rng.f()) * pr.ppm * f).max(0.9);
        sp.glow_s(pos, sz * 3.0, sz * 3.0, col_a(base, 0.35 * env * tw * gain));
        sp.glow_s(pos, sz, sz, col_a(hot, 0.8 * env * tw * gain));
    }
    }
    if p.has_layer(8) && u < 0.36 {
        let k = (1.0 - u / 0.36).powf(2.2);
        let pflash = pr.pt(0.0, 0.95, 0.0).0;
        let sz = r0 * pr.ppm * (1.15 + 0.65 * ex);
        sp.flare_s(pflash, sz, 0.2 + t * 0.4, col_a([255, 250, 234], k * 0.62 * gain));
        sp.glow_s(pflash, sz * 0.8, sz * 0.8, col_a(hot, k * 0.28 * gain));
    }
    sp.emit(painter);

    // 9 · 面向镜头的扩张冲击环
    if p.has_layer(9) && u < 0.60 {
        let uu = u / 0.60;
        let rx = r0 * pr.ppm * (0.35 + 1.15 * ease_out(uu));
        let ry = rx * 0.42;
        let c = pr.pt(0.0, 0.9, 0.0).0;
        let pts: Vec<Pos2> = (0..48)
            .map(|i| {
                let a = i as f32 / 48.0 * std::f32::consts::TAU;
                pos2(c.x + a.cos() * rx, c.y + a.sin() * ry)
            })
            .collect();
        glow_poly(
            painter,
            &pts,
            true,
            (1.05 * pr.lw()).max(0.7),
            hot,
            (1.0 - uu).powf(2.2) * 0.24 * gain,
        );
    }
}

// ── 3 · 烟雾 ──────────────────────────────────────────────────────
fn smoke(painter: &Painter, pr: &Proj, p: &VfxParams, t: f32, tex: &VfxTex, pass: usize) {
    let base = p.graded();
    let light = p.hi_color(mix3(base, [255, 248, 238], 0.36));
    let dark = [48, 46, 48];
    let deep = [26, 26, 30];
    let gain = (p.brightness / 1.2).clamp(0.6, 1.45) * p.gain_mul.clamp(0.0, 1.0);
    let rad = (0.40 + p.radius * 1.1).clamp(0.45, 1.75);
    let height = ((1.55 + p.speed_p * 0.42 + p.lifetime * 0.35)
        * (1.0 - (p.gravity - 0.15) * 0.11).clamp(0.72, 1.38))
        .clamp(1.4, 3.6);
    let life = p.lifetime.clamp(0.5, 3.0);
    let live = p.live_count();
    let turb = (p.turbulence + p.noise * 0.5).clamp(0.0, 3.2);

    if pass == 0 {
        // 0 · 体积光柱（很淡，从左上斜下）
        if p.has_layer(0) {
            let mut sp = Sprites::new(tex);
            let (top, _) = pr.pt(-0.5, 3.0, -0.8);
            let (bot, _) = pr.pt(0.7, 0.0, 0.8);
            let dir = (top - bot).normalized();
            sp.streak_s(bot, dir, 3.6 * pr.ppm, 0.55 * pr.ppm, col_a(light, 0.055 * gain));
            sp.emit(painter);
        }

        // 1 · 烟雾主体
        if p.has_layer(1) {
            let n = cnt(live, pr.mini, 0.78, 22, 70);
        let mut list = Vec::new();
        for i in 0..n {
            let h1 = hash_u(i as u32 * 13 + 3);
            let h2 = hash_u(i as u32 * 17 + 5);
            let h3 = hash_u(i as u32 * 19 + 7);
            let ph = frac(t * 0.55 / (life * 1.35) + i as f32 * 0.618 + h1 * 0.18);
            let ang = i as f32 * 2.399 + ph * 1.5 + t * 0.15;
            let spread = rad * (0.25 + 0.85 * (std::f32::consts::PI * ph).sin().powf(0.7)) * (0.45 + 0.55 * h3);
            let (spx, spz) = shape_xz(p.shape, ang, spread, 0.72);
            let x = spx + (t * 0.8 + ph * 4.0 + h1 * 6.28).sin() * turb * 0.22 * ph;
            let z = spz;
            let y = 0.12 + ph.powf(0.9) * height;
            let size = (0.26 + 0.34 * h2) * (1.0 + 1.6 * ph) * (0.8 + 0.4 * rad);
            let env = smoothstep(0.0, 0.14, ph) * (1.0 - smoothstep(0.55, 1.0, ph));
            let shade = hash_u(i as u32 * 23 + 11);
            let c = if shade < 0.42 {
                mix3(deep, dark, shade / 0.42 * 0.75)
            } else if shade < 0.80 {
                mix3(dark, [116, 110, 104], (shade - 0.42) / 0.38)
            } else {
                mix3([120, 114, 106], light, (shade - 0.80) / 0.20 * 0.65)
            };
            let alpha = env * (0.19 + 0.14 * shade) * gain;
            let rot = h1 * 6.28
                + t * (0.15 + 0.25 * h2) * if i % 2 == 0 { 1.0 } else { -1.0 };
            list.push((z, x, y, size, i % 4, rot, col_a(c, alpha)));
        }
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sp = Sprites::new(tex);
        for (z, x, y, size, var, rot, c) in list {
            let (pos, f) = pr.pt(x, y, z);
            sp.puff_s(pos, size * pr.ppm * f, rot, c, var);
        }
            sp.emit(painter);
        }
        // 2 · 地面氛围光
        if p.has_layer(2) {
            let mut sp = Sprites::new(tex);
            let (fc, _) = pr.pt(0.0, 0.05, 0.0);
            sp.glow_s(fc, rad * pr.ppm * 2.4, rad * pr.ppm * 0.7, col_a(base, 0.10 * gain));
            sp.emit(painter);
        }
        return;
    }

    let mut sp = Sprites::new(tex);
    // 3 · 前景亮烟团（受光面）
    if p.has_layer(3) {
    let n = cnt(live, pr.mini, 0.34, 12, 38);
    let mut list = Vec::new();
    for i in 0..n {
        let h1 = hash_u(i as u32 * 43 + 1);
        let h2 = hash_u(i as u32 * 47 + 2);
        let ph = frac(t * 0.62 / (life * 1.35) + i as f32 * 0.618 + h1 * 0.2);
        let ang = i as f32 * 2.399 + ph * 1.8 + 0.7 + t * 0.18;
        let spread = rad * (0.20 + 0.62 * (std::f32::consts::PI * ph).sin().powf(0.7)) * (0.45 + 0.55 * h2);
        let (spx, spz) = shape_xz(p.shape, ang, spread, 0.6);
        let x = spx + 0.14 + (t * 0.7 + ph * 3.7 + h1 * 6.28).sin() * turb * 0.18 * ph;
        let z = spz + 0.15;
        let y = 0.15 + ph.powf(0.9) * height * 0.92;
        let size = (0.18 + 0.24 * h2) * (1.0 + 1.25 * ph);
        let env = smoothstep(0.0, 0.16, ph) * (1.0 - smoothstep(0.55, 1.0, ph));
        let c = mix3([134, 126, 116], light, hash_u(i as u32 * 53 + 5) * 0.8);
        let alpha = env * (0.10 + 0.10 * h1) * gain;
        let rot = h1 * 6.28 + t * (0.2 + 0.2 * h2);
        list.push((z, x, y, size, i % 4, rot, col_a(c, alpha)));
    }
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (z, x, y, size, var, rot, c) in list {
        let (pos, f) = pr.pt(x, y, z);
        sp.puff_s(pos, size * pr.ppm * f, rot, c, var);
    }
    }
    // 4 · 浮尘
    if p.has_layer(4) {
    for i in 0..cnt(live, pr.mini, 0.3, 10, 32) {
        let h1 = hash_u(i as u32 * 59 + 7);
        let h2 = hash_u(i as u32 * 61 + 11);
        let ph = frac(t * 0.8 / life + i as f32 * 0.618);
        let ang = i as f32 * 2.399 + t * 0.3;
        let rr = rad * (0.2 + 0.8 * h2);
        let (dx, dz) = shape_xz(p.shape, ang, rr, 0.7);
        let (pos, f) = pr.pt(dx, 0.2 + ph * height * 0.9, dz);
        let env = (std::f32::consts::PI * ph).sin().powf(0.7);
        let tw = 0.5 + 0.5 * (t * 4.0 + i as f32).sin();
        let sz = ((0.022 + 0.022 * h1) * pr.ppm * f).max(0.8);
        sp.glow_s(pos, sz * 3.4, sz * 3.4, col_a(light, 0.22 * env * tw * gain));
        sp.glow_s(pos, sz, sz, col_a([255, 246, 232], 0.58 * env * tw * gain));
    }
    }
    // 5 · 体积补光
    if p.has_layer(5) {
        let (glowp, _) = pr.pt(-0.2, 1.6, -0.3);
        sp.glow_s(glowp, rad * pr.ppm * 1.6, height * pr.ppm * 0.55, col_a(light, 0.07 * gain));
    }
    sp.emit(painter);
}

// ── 4 · 雨雪 ──────────────────────────────────────────────────────
fn snow(painter: &Painter, pr: &Proj, p: &VfxParams, t: f32, tex: &VfxTex, pass: usize) {
    let base = p.graded();
    let cold = mix3(base, [170, 205, 245], 0.45);
    let white = p.hi_color(mix3(base, [255, 255, 255], 0.6));
    let gain = (p.brightness / 1.2).clamp(0.55, 1.45) * p.gain_mul.clamp(0.0, 1.0);
    let life = p.lifetime.clamp(0.4, 3.0);
    let live = p.live_count();
    let spd = (p.speed_p / 0.35).clamp(0.4, 1.9)
        * (1.0 - (p.gravity + 2.2).clamp(-2.0, 3.0) * 0.10).clamp(0.62, 1.4);
    let wind = (p.turbulence + p.noise * 0.4).clamp(0.0, 3.0) * 0.3;
    let mini = pr.mini;
    let shape_k = match p.shape % 4 {
        1 => 0.60,
        2 => 1.12,
        3 => 1.32,
        _ => 1.0,
    };

    if pass == 0 {
        // 0 · 天光与地面积雪反光
        if p.has_layer(0) {
            let mut sp = Sprites::new(tex);
            let (sky, _) = pr.pt(0.0, 2.6, -1.0);
            sp.glow_s(sky, 2.8 * pr.ppm, 1.6 * pr.ppm, col_a(cold, 0.10 * gain));
            let (gc, _) = pr.pt(0.0, 0.03, 0.0);
            sp.glow_s(gc, 2.6 * pr.ppm, 0.75 * pr.ppm, col_a(base, 0.13 * gain));
            sp.emit(painter);
        }

        // 1 · 低雾
        if p.has_layer(1) {
        let mut sp = Sprites::new(tex);
        let n = cnt(live, mini, 0.16, 4, 12);
        for i in 0..n {
            let h1 = hash_u(i as u32 * 73 + 3);
            let h2 = hash_u(i as u32 * 79 + 5);
            let x = (h1 - 0.5) * 3.4 + (t * 0.25 + i as f32).sin() * 0.2 * (0.4 + wind);
            let z = -0.9 + h2 * 1.6;
            let y = 0.10 + 0.06 * (i % 3) as f32;
            let size = 0.34 + 0.28 * h2;
            let alpha = (0.055 + 0.035 * h1) * gain * (0.75 + 0.25 * (t * 0.6 + i as f32).sin());
            let (mpos, mf) = pr.pt(x, y, z);
            sp.puff_s(
                mpos,
                size * pr.ppm * mf,
                h1 * 6.28 + t * 0.05,
                col_a(mix3([96, 114, 140], base, 0.28), alpha),
                (i % 4) as usize,
            );
        }
        sp.emit(painter);
        }
        return;
    }

    let mut sp = Sprites::new(tex);

    // 2 · 斜雨丝（细长半透明，在雪片后面）
    if p.has_layer(2) {
    let n_rain = cnt(live, mini, 0.55, 16, 64);
    for i in 0..n_rain {
        let h1 = hash_u(i as u32 * 83 + 7);
        let h2 = hash_u(i as u32 * 89 + 11);
        let ph = frac(t * (0.95 + 0.4 * h1) / (life.max(0.6)) + i as f32 * 0.618 + h2 * 0.2);
        let x0 = (h1 - 0.5) * 4.4 * shape_k;
        let z = -0.9 + h2 * 1.8;
        let y = 2.9 - ph * 3.2;
        let x = x0 + (2.9 - y) * 0.22 + (t * 0.9 + h2 * 6.28).sin() * 0.12 * wind;
        let (head, f) = pr.pt(x, y, z);
        let (tail, _) = pr.pt(x - 0.16, y + 0.55 * spd.clamp(0.5, 1.4), z);
        let dir = (head - tail).normalized();
        let env = smoothstep(0.0, 0.08, ph) * (1.0 - smoothstep(0.88, 1.0, ph));
        let len = (tail - head).length().max(6.0) * (1.0 + 0.35 * h1);
        let w = ((0.011 + 0.006 * h2) * pr.ppm * f).max(0.7);
        sp.streak_s(
            head,
            dir,
            len,
            w,
            col_a(mix3([195, 220, 245], base, 0.5), env * 0.26 * gain),
        );
    }
    }

    // 3 · 雪花
    if p.has_layer(3) {
    let n_flake = cnt(live, mini, 1.05, 40, 128);
    for i in 0..n_flake {
        let h1 = hash_u(i as u32 * 97 + 13);
        let h2 = hash_u(i as u32 * 101 + 17);
        let h3 = hash_u(i as u32 * 103 + 19);
        let ph = frac(t * (0.48 + 0.28 * h1) / life + i as f32 * 0.618 + h2 * 0.3);
        let fall_spd = 0.75 + 0.55 * spd;
        let mut x = (h2 - 0.5) * 4.6 * shape_k + (t * 0.7 * (0.5 + wind) + h1 * 6.28).sin() * (0.18 + 0.22 * h3)
            + (t * 0.25 * (0.4 + wind));
        x = (x + 2.4).rem_euclid(4.8) - 2.4;
        let z = -0.9 + h3 * 1.7;
        let y = 2.85 - (ph * fall_spd + 0.15).min(1.0) * 3.15;
        let (pos, f) = pr.pt(x, y, z);
        let env = smoothstep(0.0, 0.08, ph) * (1.0 - smoothstep(0.88, 1.0, ph));
        let tw = 0.72 + 0.28 * (t * 7.0 + i as f32 * 1.7).sin();
        let near = i % 11 == 0;
        let size_m = if near { 0.060 + 0.04 * h1 } else { 0.015 + 0.026 * h1 };
        let sz = (size_m * pr.ppm * f).max(0.85);
        let col = if near { cold } else { white };
        sp.glow_s(pos, sz * 2.4, sz * 2.4, col_a(cold, env * 0.24 * gain));
        sp.glow_s(pos, sz, sz, col_a(col, env * tw * 0.88 * gain));
        if i % 9 == 0 {
            sp.flare_s(pos, sz * 4.6, t * 0.4 + h1 * 6.28, col_a(white, env * tw * 0.42 * gain));
        }
    }
    }

    // 4 · 前景大虚焦雪片
    if p.has_layer(4) {
    for i in 0..(if mini { 3 } else { 7 }) {
        let h1 = hash_u(i as u32 * 109 + 23);
        let h2 = hash_u(i as u32 * 113 + 29);
        let ph = frac(t * (0.35 + 0.2 * h1) / life + i as f32 * 0.37 + h2);
        let x = (h1 - 0.5) * 5.0 + (t * 0.5 + i as f32).sin() * 0.35;
        let y = 2.6 - ph * 3.4;
        let (pos, f) = pr.pt(x, y, 0.9 + h2 * 0.4);
        let sz = (0.09 + 0.06 * h2) * pr.ppm * f;
        let env = (std::f32::consts::PI * ph).sin().powf(0.8);
        sp.glow_s(pos, sz * 1.7, sz * 1.7, col_a(cold, env * 0.16 * gain));
    }
    }
    sp.emit(painter);

    // 5 · 地面涟漪 / 水花
    if p.has_layer(5) {
    for i in 0..(if mini { 4 } else { 10 }) {
        let h1 = hash_u(i as u32 * 127 + 31);
        let h2 = hash_u(i as u32 * 131 + 37);
        let ph = frac(t * 1.8 + i as f32 * 0.37 + h1);
        if ph < 0.5 {
            let uu = ph / 0.5;
            let x = (h1 - 0.5) * 2.6;
            let z = -0.4 + h2 * 0.9;
            let rr = 0.04 + 0.15 * uu;
            let pts = floor_points(pr, x, z, rr, 0.012, 18);
            glow_poly(
                painter,
                &pts,
                true,
                (1.15 * pr.lw()).max(0.6),
                cold,
                (1.0 - uu) * 0.42 * gain,
            );
            if i % 3 == 0 {
                let mut sp2 = Sprites::new(tex);
                let (pc, f) = pr.pt(x, 0.05 + 0.10 * uu, z);
                let sz = (0.02 * pr.ppm * f).max(0.9);
                sp2.glow_s(pc, sz * 2.6, sz * 2.6, col_a(white, (1.0 - uu) * 0.3 * gain));
                sp2.emit(painter);
            }
        }
    }
    }

    // 6 · 冰晶闪点
    if p.has_layer(6) {
    let mut sp = Sprites::new(tex);
    for i in 0..cnt(live, mini, 0.25, 8, 26) {
        let h1 = hash_u(i as u32 * 137 + 41);
        let h2 = hash_u(i as u32 * 139 + 43);
        let ang = h1 * 6.28 + t * 0.2;
        let rr = 0.5 + 0.9 * h2;
        let (cx, cz) = shape_xz(p.shape, ang, rr, 0.6);
        let (pos, f) = pr.pt(cx, 0.04 + 0.12 * h1, cz);
        let tw = ((t * 2.6 + i as f32 * 1.9).sin().max(0.0)).powi(2);
        let sz = ((0.018 + 0.015 * h2) * pr.ppm * f).max(0.8);
        sp.glow_s(pos, sz * 3.0, sz * 3.0, col_a(cold, 0.35 * tw * gain));
        sp.glow_s(pos, sz, sz, col_a(white, 0.9 * tw * gain));
    }
    sp.emit(painter);
    }
}

// ── 5 · 魔法阵 ────────────────────────────────────────────────────
fn magic_circle(painter: &Painter, pr: &Proj, p: &VfxParams, t: f32, tex: &VfxTex, pass: usize) {
    let base = p.graded();
    let hot = p.hi_color(mix3(base, [255, 246, 255], 0.68));
    let gain = (p.brightness / 1.3).clamp(0.55, 1.45) * p.gain_mul.clamp(0.0, 1.0);
    let life = p.lifetime.clamp(0.4, 3.0);
    let live = p.live_count();
    let r = (0.85 + p.radius * 1.45).clamp(0.9, 2.6);
    let lw = pr.lw().max(0.5);
    let pulse = 0.82 + 0.18 * (t * (2.6 + p.noise * 1.6)).sin();
    let mini = pr.mini;
    let rise = 2.35 * (1.0 - p.gravity * 0.16).clamp(0.6, 1.45);
    let turb = p.turbulence.clamp(0.0, 3.0);

    if pass == 0 {
        // 0 · 地面光晕
        if p.has_layer(0) {
            let mut sp = Sprites::new(tex);
            let (c, _) = pr.pt(0.0, 0.01, 0.0);
            sp.glow_s(c, r * pr.ppm * 1.55, r * pr.ppm * 0.55, col_a(base, 0.19 * gain * pulse));
            sp.glow_s(c, r * pr.ppm * 0.9, r * pr.ppm * 0.30, col_a(base, 0.16 * gain * pulse));
            sp.emit(painter);
        }
        let rune_col = mix3(base, [255, 232, 250], 0.36);
        let tick_col = mix3(base, [255, 232, 250], 0.25);

        // 1 · 外圈双环 + 刻度
        if p.has_layer(1) {
        for (rr, _rot, w, col, a) in [
            (r, t * 0.22, 1.9 * lw, base, 0.92 * gain * pulse),
            (r * 0.93, -t * 0.16, 0.95 * lw, rune_col, 0.72 * gain),
        ] {
            let pts = floor_points(pr, 0.0, 0.0, rr, 0.012, if mini { 40 } else { 64 });
            glow_poly(painter, &pts, true, w.max(0.75), col, a);
        }
        let ticks = if mini { 20 } else { 48 };
        for i in 0..ticks {
            let a = i as f32 / ticks as f32 * std::f32::consts::TAU + t * 0.18;
            let len = if i % 4 == 0 { r * 0.065 } else { r * 0.030 };
            let p0 = pr.p([a.cos() * r * 0.94, 0.013, a.sin() * r * 0.94]);
            let p1 = pr.p([a.cos() * (r * 0.94 + len), 0.013, a.sin() * (r * 0.94 + len)]);
            painter.line_segment(
                [p0, p1],
                Stroke::new((if i % 4 == 0 { 1.4 } else { 0.9 }) * lw, col_a(tick_col, 0.72 * gain)),
            );
        }
        }
        // 2 · 符文圈（反向慢转）
        if p.has_layer(2) {
        let n_run = if mini { 10 } else { 24 };
        for i in 0..n_run {
            let a = i as f32 / n_run as f32 * std::f32::consts::TAU - t * 0.30;
            draw_rune(
                painter,
                pr,
                0.0,
                0.0,
                r * 0.82,
                a,
                r * 0.062,
                i as u32,
                rune_col,
                0.80 * gain,
                (0.9 * lw).max(0.6),
            );
        }
        }
        // 3 · 中圈
        if p.has_layer(3) {
            let pts = floor_points(pr, 0.0, 0.0, r * 0.72, 0.013, 48);
            glow_poly(painter, &pts, true, (0.95 * lw).max(0.7), base, 0.68 * gain);
        }
        // 4 · 双正方形叠成八芒星（对转）
        if p.has_layer(4) {
        for k in 0..2 {
            let pts = floor_poly_pts(
                pr,
                0.0,
                0.0,
                r * 0.68,
                4,
                t * 0.26 + k as f32 * std::f32::consts::FRAC_PI_4,
                0.014,
            );
            glow_poly(painter, &pts, true, (1.35 * lw).max(0.75), base, 0.85 * gain * pulse);
        }
        }
        // 5 · 内层三角 + 小环 + 四角小法印
        if p.has_layer(5) {
        let pts = floor_poly_pts(pr, 0.0, 0.0, r * 0.44, 3, -t * 0.48, 0.015);
        glow_poly(painter, &pts, true, (1.25 * lw).max(0.75), hot, 0.85 * gain);
        for rr in [0.44, 0.21, 0.12] {
            let pts = floor_points(pr, 0.0, 0.0, r * rr, 0.015, 40);
            glow_poly(painter, &pts, true, (1.0 * lw).max(0.7), base, 0.75 * gain);
        }
        // 四角小法印
        for i in 0..4 {
            let a = t * 0.26 + i as f32 * std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_4;
            let pts = floor_points(pr, a.cos() * r * 0.56, a.sin() * r * 0.56, r * 0.055, 0.016, 20);
            glow_poly(painter, &pts, true, (1.0 * lw).max(0.65), hot, 0.8 * gain);
        }
        }
        return;
    }

    let mut sp = Sprites::new(tex);
    // 6 · 中心升起的光柱（拖尾朝上，亮头在地面）
    if p.has_layer(6) {
        let (basep, _) = pr.pt(0.0, 0.02, 0.0);
        let (topp, _) = pr.pt(0.0, 2.5, 0.0);
        let dir = (basep - topp).normalized();
        sp.streak_s(basep, dir, (topp - basep).length(), r * pr.ppm * 0.40, col_a(base, 0.11 * gain * pulse));
        sp.streak_s(basep, dir, (topp - basep).length() * 0.82, r * pr.ppm * 0.12, col_a(hot, 0.14 * gain * pulse));
    }

    // 7 · 上升光尘
    if p.has_layer(7) {
    for i in 0..cnt(live, mini, 0.95, 30, 92) {
        let h1 = hash_u(i as u32 * 149 + 3);
        let h2 = hash_u(i as u32 * 151 + 7);
        let ph = frac(t * 0.8 / life + i as f32 * 0.618 + h1 * 0.22);
        let ang = i as f32 * 2.399 + ph * 4.0 + t * (0.35 + p.speed_p * 0.14);
        let rr = r * (0.14 + 0.78 * h2) * (1.0 - 0.18 * ph)
            * (1.0 + (t * 1.7 + i as f32).sin() * turb * 0.07);
        let (mx, mz) = shape_xz(p.shape, ang, rr, 0.82);
        let (pos, f) = pr.pt(mx, 0.05 + ph * rise, mz);
        let env = (std::f32::consts::PI * ph).sin().powf(0.6);
        let tw = 0.6 + 0.4 * (t * 9.0 + h1 * 20.0).sin();
        let sz = ((0.016 + 0.032 * h2) * pr.ppm * f).max(0.95);
        sp.glow_s(pos, sz * 2.8, sz * 2.8, col_a(base, 0.30 * env * gain));
        if i % 3 == 0 {
            sp.flare_s(pos, sz * 4.8, t * 0.5 + h1 * 6.28, col_a(hot, 0.78 * env * tw * gain));
        }
        sp.glow_s(pos, sz, sz, col_a(mix3(hot, [255, 255, 255], 0.45), 0.92 * env * tw * gain));
    }
    }
    // 8 · 绕身能量光带（两条反向）
    if p.has_layer(8) {
    for k in 0..2 {
        let lead = t * 1.35 * if k == 0 { 1.0 } else { -1.0 } + k as f32 * std::f32::consts::PI;
        let nseg = 22;
        for j in 0..nseg {
            let a = lead - j as f32 * 0.068 * if k == 0 { 1.0 } else { -1.0 };
            let y = 0.62 + 0.24 * (a * 0.8).sin() + j as f32 * 0.003;
            let (pos, f) = pr.pt(a.cos() * r * 0.98, y, a.sin() * r * 0.98);
            let af = (1.0 - j as f32 / nseg as f32).powf(1.5);
            let sz = ((0.030 + 0.022 * af) * pr.ppm * f).max(0.95);
            sp.glow_s(pos, sz * 2.1, sz * 2.1, col_a(base, af * 0.24 * gain));
            sp.glow_s(pos, sz, sz, col_a(mix3(hot, [255, 255, 255], 0.35), af * 0.82 * gain));
            if j % 4 == 0 {
                sp.flare_s(pos, sz * 3.2, t * 0.8 + j as f32, col_a(hot, af * 0.55 * gain));
            }
        }
    }
    }
    // 9 · 中心耀斑
    if p.has_layer(9) {
        let (cf, _) = pr.pt(0.0, 1.02, 0.0);
        sp.flare_s(cf, r * pr.ppm * 0.22, t * 0.3, col_a(hot, 0.35 * gain * pulse));
    }
    sp.emit(painter);
}

// ── 6 · 治疗光环 ──────────────────────────────────────────────────
fn heal_aura(painter: &Painter, pr: &Proj, p: &VfxParams, t: f32, tex: &VfxTex, pass: usize) {
    let base = p.graded();
    let gold = mix3(base, [255, 238, 180], 0.45);
    let hot = p.hi_color(mix3(base, [255, 255, 240], 0.66));
    let gain = (p.brightness / 1.3).clamp(0.55, 1.45) * p.gain_mul.clamp(0.0, 1.0);
    let life = p.lifetime.clamp(0.4, 3.0);
    let live = p.live_count();
    let r = (0.80 + p.radius * 1.15).clamp(0.85, 2.3);
    let lw = pr.lw().max(0.5);
    let pulse = 0.80 + 0.20 * (t * (2.2 + p.noise * 1.6)).sin();
    let mini = pr.mini;
    let rise = 2.50 * (1.0 - p.gravity * 0.16).clamp(0.6, 1.45);
    let turb = p.turbulence.clamp(0.0, 3.0);

    if pass == 0 {
        // 0 · 地面光晕
        if p.has_layer(0) {
            let mut sp = Sprites::new(tex);
            let (c, _) = pr.pt(0.0, 0.01, 0.0);
            sp.glow_s(c, r * pr.ppm * 1.5, r * pr.ppm * 0.55, col_a(base, 0.16 * gain * pulse));
            sp.glow_s(c, r * pr.ppm * 0.85, r * pr.ppm * 0.28, col_a(gold, 0.15 * gain * pulse));
            sp.emit(painter);
        }

        // 1 · 地面光环
        if p.has_layer(1) {
        for (rr, _rot, w, col, a) in [
            (r, t * 0.20, 2.0 * lw, base, 0.9 * gain * pulse),
            (r * 0.92, -t * 0.14, 1.05 * lw, gold, 0.82 * gain * pulse),
            (r * 0.62, t * 0.32, 1.0 * lw, hot, 0.65 * gain),
        ] {
            let pts = floor_points(pr, 0.0, 0.0, rr, 0.012, if mini { 36 } else { 56 });
            glow_poly(painter, &pts, true, w.max(0.75), col, a);
        }
        }
        // 2 · 法阵符文：环上的 + 字 + 内圈小花瓣
        if p.has_layer(2) {
        let n = if mini { 6 } else { 12 };
        for i in 0..n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU + t * 0.24;
            floor_plus(
                painter,
                pr,
                0.0,
                0.0,
                r * 0.78,
                a,
                r * 0.055,
                hot,
                0.85 * gain,
                (1.15 * lw).max(0.7),
            );
        }
        // 内圈小花瓣弧度（用多边形近似）
        for i in 0..(if mini { 4 } else { 8 }) {
            let a = i as f32 / 8.0 * std::f32::consts::TAU - t * 0.18;
            let pts = floor_points(pr, a.cos() * r * 0.40, a.sin() * r * 0.40, r * 0.075, 0.014, 18);
            glow_poly(painter, &pts, true, (0.95 * lw).max(0.65), gold, 0.65 * gain);
        }
        }
        return;
    }

    let mut sp = Sprites::new(tex);
    // 3 · 垂直圣光柱（宽柔光 + 细亮芯 + 两侧副柱）
    if p.has_layer(3) {
        let (basep, _) = pr.pt(0.0, 0.02, 0.0);
        let (topp, _) = pr.pt(0.0, 2.75, 0.0);
        let dir = (basep - topp).normalized();
        let plen = (topp - basep).length();
        sp.streak_s(basep, dir, plen, r * pr.ppm * 0.42, col_a(base, 0.105 * gain * pulse));
        sp.streak_s(basep, dir, plen * 0.86, r * pr.ppm * 0.15, col_a(gold, 0.135 * gain * pulse));
        for sx in [-0.55f32, 0.55] {
            let (sb, f) = pr.pt(sx * r, 0.02, 0.15);
            let (st, _) = pr.pt(sx * r * 0.8, 2.3, 0.15);
            sp.streak_s(
                sb,
                (sb - st).normalized(),
                (st - sb).length() * f.min(1.2),
                r * pr.ppm * 0.20,
                col_a(gold, 0.065 * gain * pulse),
            );
        }
    }

    // 4 · 上升光点
    if p.has_layer(4) {
    for i in 0..cnt(live, mini, 0.9, 28, 86) {
        let h1 = hash_u(i as u32 * 157 + 3);
        let h2 = hash_u(i as u32 * 163 + 5);
        let ph = frac(t * 0.78 / life + i as f32 * 0.618 + h1 * 0.2);
        let ang = i as f32 * 2.399 + ph * 3.2 + t * (0.32 + p.speed_p * 0.15);
        let rr = r * (0.20 + 0.72 * h2) * (1.0 - 0.22 * ph)
            * (1.0 + (t * 1.5 + i as f32).sin() * turb * 0.07);
        let (mx, mz) = shape_xz(p.shape, ang, rr, 0.8);
        let (pos, f) = pr.pt(mx, 0.05 + ph * rise, mz);
        let env = (std::f32::consts::PI * ph).sin().powf(0.65);
        let tw = 0.62 + 0.38 * (t * 7.5 + h1 * 20.0).sin();
        let sz = ((0.016 + 0.032 * h2) * pr.ppm * f).max(0.95);
        let col = if i % 3 == 0 { gold } else { base };
        sp.glow_s(pos, sz * 2.8, sz * 2.8, col_a(col, 0.28 * env * gain));
        sp.glow_s(pos, sz, sz, col_a(mix3(hot, [255, 255, 255], 0.45), 0.9 * env * tw * gain));
        if i % 4 == 0 {
            sp.flare_s(pos, sz * 4.2, t * 0.6 + h1 * 6.28, col_a(gold, 0.6 * env * tw * gain));
        }
    }
    }

    // 5 · 螺旋光带（两条）
    if p.has_layer(5) {
    for k in 0..2 {
        let phase = k as f32 * std::f32::consts::PI;
        let nseg = if mini { 18 } else { 30 };
        for j in 0..nseg {
            let u = j as f32 / nseg as f32;
            let a = t * (0.85 + p.speed_p * 0.22) + phase + u * std::f32::consts::TAU * 1.15;
            let y = 0.10 + u * 2.15 * (rise / 2.50);
            let rr = r * (0.58 + 0.12 * (u * 5.0 + t).sin())
                * (1.0 + (u * 9.0 + t * 2.0).sin() * turb * 0.05);
            let (rx, rz) = shape_xz(p.shape, a, rr, 0.85);
            let (pos, f) = pr.pt(rx, y, rz);
            let af = (std::f32::consts::PI * u).sin().powf(0.6);
            let sz = ((0.026 + 0.018 * af) * pr.ppm * f).max(0.95);
            sp.glow_s(pos, sz * 2.3, sz * 2.3, col_a(base, 0.18 * af * gain));
            sp.glow_s(pos, sz, sz, col_a(gold, 0.72 * af * gain));
            if j % 5 == 0 {
                sp.flare_s(pos, sz * 3.0, t * 0.6 + j as f32, col_a(gold, af * 0.5 * gain));
            }
        }
    }
    }
    // 6 · 中心耀斑
    if p.has_layer(6) {
        let (hflower, _) = pr.pt(0.0, 1.15, 0.0);
        sp.flare_s(hflower, r * pr.ppm * 0.26, t * 0.4, col_a(gold, 0.42 * gain * pulse));
    }
    sp.emit(painter);

    // 7 · 加号光点（矢量，带辉光）
    if p.has_layer(7) {
    let nplus = if mini { 5 } else { 12 };
    for i in 0..nplus {
        let h1 = hash_u(i as u32 * 167 + 7);
        let h2 = hash_u(i as u32 * 173 + 11);
        let ph = frac(t * 0.75 / life + i as f32 * 0.618 + h1 * 0.3);
        let ang = i as f32 * 2.399 + ph * 2.4 + 0.6;
        let rr = r * (0.3 + 0.6 * h2);
        let (px, pz) = shape_xz(p.shape, ang, rr, 0.8);
        let (pos, f) = pr.pt(px, 0.25 + ph * 2.2 * (rise / 2.50), pz);
        let env = (std::f32::consts::PI * ph).sin().powf(0.65);
        let sz = ((0.045 + 0.03 * h2) * pr.ppm * f).max(1.6);
        let tw = 0.65 + 0.35 * (t * 5.0 + i as f32 * 2.0).sin();
        draw_plus(painter, pos, sz, (t * 0.7 + h1 * 3.0).sin() * 0.18, hot, env * tw * 0.92 * gain);
    }
    }
    // 8 · 飘升叶片
    if p.has_layer(8) {
    let nleaf = if mini { 4 } else { 10 };
    for i in 0..nleaf {
        let h1 = hash_u(i as u32 * 179 + 13);
        let h2 = hash_u(i as u32 * 181 + 17);
        let ph = frac(t * 0.55 / life + i as f32 * 0.618 + h1 * 0.3);
        let ang = i as f32 * 2.399 + ph * 3.4 + t * 0.4;
        let rr = r * (0.3 + 0.55 * h2) * (1.0 - 0.15 * ph);
        let (lx, lz) = shape_xz(p.shape, ang, rr, 0.8);
        let (pos, f) = pr.pt(lx, 0.25 + ph * 1.9 * (rise / 2.50), lz);
        let env = (std::f32::consts::PI * ph).sin().powf(0.5);
        let len = ((0.075 + 0.035 * h1) * pr.ppm * f).max(3.2);
        let wid = len * (0.22 + 0.10 * (t * 2.6 + i as f32).sin());
        draw_leaf(
            painter,
            pos,
            t * 1.4 + h1 * 6.28,
            len,
            wid,
            mix3(base, [255, 238, 170], h2 * 0.5),
            mix3(hot, [255, 255, 255], 0.3),
            env * 0.9 * gain,
        );
    }
    }
}

// ── 7 · 暗影冲击 ──────────────────────────────────────────────────
fn shadow_burst(painter: &Painter, pr: &Proj, p: &VfxParams, t: f32, tex: &VfxTex, pass: usize) {
    let dur = p.dur.max(0.3);
    let u = (t / dur).clamp(0.0, 1.0);
    let base = p.graded();
    let hot = p.hi_color(mix3(base, [255, 170, 225], 0.55));
    let deep = [40, 18, 52];
    let void_c = [14, 8, 20];
    let gain = (p.brightness / 1.3).clamp(0.55, 1.45) * p.gain_mul.clamp(0.0, 1.0);
    let live = p.live_count();
    let r0 = (0.55 + p.radius * 1.35).clamp(0.65, 2.2);
    let ex = 1.0 - (-u * (4.5 + p.turbulence * 0.8 + p.noise * 0.5)).exp();
    let grow = ease_out((u / 0.34).clamp(0.0, 1.0));
    let fade = 1.0 - smoothstep(0.82, 1.0, u);
    let mini = pr.mini;
    let lw = pr.lw().max(0.5);

    if pass == 0 {
        // 0 · 地面暗光
        if p.has_layer(0) {
            let mut sp = Sprites::new(tex);
            let (c, _) = pr.pt(0.0, 0.01, 0.0);
            sp.glow_s(c, r0 * pr.ppm * 1.9, r0 * pr.ppm * 0.62, col_a(base, 0.26 * gain * fade));
            sp.emit(painter);
        }

        // 1 · 虚空法阵：暗盘 + 两圈锯齿边
        if p.has_layer(1) {
        let mut pts = vec![
            pr.p([-r0 * 1.5, 0.012, 0.0]),
            pr.p([0.0, 0.012, -r0 * 0.62]),
            pr.p([r0 * 1.5, 0.012, 0.0]),
            pr.p([0.0, 0.012, r0 * 0.62]),
        ];
        let c_dark = col_a(void_c, 0.72);
        painter.add(Shape::convex_polygon(
            std::mem::take(&mut pts),
            c_dark,
            Stroke::new(1.0_f32, col_a(base, 0.35 * gain)),
        ));
        for (rr, w, a) in [
            (r0 * 1.08, 2.0 * lw, 0.85 * gain * fade),
            (r0 * 0.74, 1.2 * lw, 0.62 * gain * fade),
        ] {
            let pts = floor_points(pr, 0.0, 0.0, rr, 0.013, 48);
            glow_poly(painter, &pts, true, w.max(0.75), base, a);
        }
        // 锯齿法阵边
        let n = if mini { 10 } else { 20 };
        let mut jag = Vec::new();
        for i in 0..n * 2 {
            let a = i as f32 / (n * 2) as f32 * std::f32::consts::TAU + t * 0.2;
            let rr = r0 * (1.02 + if i % 2 == 0 { 0.10 } else { -0.06 });
            jag.push(pr.p([a.cos() * rr, 0.014, a.sin() * rr]));
        }
        glow_poly(painter, &jag, true, (1.1 * lw).max(0.65), hot, 0.55 * gain * fade);
        }
        // 2 · 地面裂纹（紫黑 + 亮边）
        if p.has_layer(2) {
        for i in 0..(if mini { 5 } else { 10 }) {
            let ang = i as f32 / 10.0 * std::f32::consts::TAU + hash_u(i * 17 + 5) * 0.35;
            let outer = r0 * (0.6 + 1.1 * ex) * (0.65 + 0.35 * hash_u(i * 11 + 1));
            let mut pts = Vec::new();
            for j in 0..4 {
                let t01 = j as f32 / 3.0;
                let rr = outer * t01;
                let zig = (hash_u(i as u32 * 37 + j as u32 * 11 + 3) - 0.5) * 0.25 * outer * (1.0 - t01 * 0.3);
                let a = ang + zig / rr.max(0.2);
                pts.push(pr.p([a.cos() * rr, 0.015, a.sin() * rr]));
            }
            glow_poly(painter, &pts, false, (1.2 * lw).max(0.7), base, 0.65 * gain * fade);
        }
        }

        // 3 · 背后暗烟
        if p.has_layer(3) {
        let n_sm = cnt(live, mini, 0.45, 14, 42);
        let mut list = Vec::new();
        for i in 0..n_sm {
            let mut rng = Rng::new(i as u32 * 211 + 7);
            let ang = rng.range(0.0, std::f32::consts::TAU);
            let dist = r0 * (0.45 + 0.85 * rng.f()) * ex;
            let (smx, smz) = shape_xz(p.shape, ang, dist, 0.7);
            let x = smx;
            let z = smz;
            let y = (0.15 + 0.75 * rng.f()) * ex + 0.12;
            let size = (0.28 + 0.34 * rng.f()) * (0.55 + 0.9 * ex);
            let rot = rng.range(0.0, 6.28) + t * 0.3 * rng.signed();
            let c = mix3(void_c, deep, rng.f() * 0.7);
            let alpha = smoothstep(0.0, 0.16, u) * (1.0 - smoothstep(0.58, 1.0, u)) * 0.42 * gain;
            list.push((z, x, y, size, i % 4, rot, col_a(c, alpha)));
            // 靠近地面的品红底光团
            if i % 2 == 0 {
                let c2 = mix3(base, deep, 0.4);
                list.push((
                    z - 0.05,
                    x * 0.9,
                    y * 0.4 + 0.1,
                    size * 0.72,
                    (i + 1) % 4,
                    rot * 0.6,
                    col_a(c2, alpha * 0.5),
                ));
            }
        }
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sp = Sprites::new(tex);
        for (z, x, y, size, var, rot, c) in list {
            let (pos, f) = pr.pt(x, y, z);
            sp.puff_s(pos, size * pr.ppm * f, rot, c, var);
        }
        sp.emit(painter);
        }
        return;
    }

    // 4 · 暗影尖刺（从地面炸开，暗色实体 + 品红亮边）
    if p.has_layer(4) {
    let n_spike = if mini { 5 } else { 9 };
    let mut spikes = Vec::new();
    for i in 0..n_spike {
        let mut rng = Rng::new(i as u32 * 223 + 11);
        let ang = i as f32 / n_spike as f32 * std::f32::consts::TAU + rng.range(-0.18, 0.18) + 0.2;
        let r_base = r0 * rng.range(0.34, 0.9);
        let len = (0.55 + 0.65 * rng.f()) * (0.8 + p.speed_p * 0.08) * grow;
        let w = r0 * rng.range(0.10, 0.16);
        let outward = rng.range(0.35, 0.72);
        let (sa, ca) = ang.sin_cos();
        let (bx0, bz0) = shape_xz(p.shape, ang, r_base, 0.9);
        let base = [bx0, 0.02, bz0];
        let bl = [base[0] - sa * w, 0.02, base[2] + ca * w];
        let br = [base[0] + sa * w, 0.02, base[2] - ca * w];
        let (tx0, tz0) = shape_xz(p.shape, ang, r_base + len * outward, 0.9);
        let tip = [
            tx0,
            0.02 + len * (0.8 + 0.3 * rng.f()),
            tz0,
        ];
        let mid_z = (base[2] + tip[2]) * 0.5;
        spikes.push((
            mid_z,
            pr.p(bl),
            pr.p(br),
            pr.p(tip),
            pr.p(base),
            i % 3,
        ));
    }
    spikes.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, bl, br, tip, base_pt, _) in spikes {
        let fill = col_a(void_c, 0.94 * fade + 0.05);
        let edge = col_a(hot, 0.8 * gain * fade);
        screen_poly(painter, &[bl, br, tip], fill, col_a(base, 0.55 * gain * fade), (1.1 * lw).max(0.7));
        painter.line_segment([bl, tip], Stroke::new((1.4 * lw).max(0.75), edge));
        painter.line_segment([base_pt, tip], Stroke::new((0.8 * lw).max(0.55), col_a(base, 0.55 * gain * fade)));
    }
    }

    // 5 · 暗影能量触须（抖动鞭状折线）
    if p.has_layer(5) {
    let frame = (t * (10.0 + p.noise * 8.0)).floor() as u32;
    for k in 0..(if mini { 2 } else { 3 }) {
        let mut rng = Rng::new(frame.wrapping_mul(313).wrapping_add(k as u32 * 97 + 5));
        let ang = k as f32 * 2.1 + 0.5 + rng.range(-0.4, 0.4);
        let reach = r0 * (1.25 + 0.35 * rng.f()) * grow;
        let mut pts = Vec::new();
        for j in 0..9 {
            let t01 = j as f32 / 8.0;
            let rr = reach * t01;
            let wig = (j as f32 * 1.7 + t * 9.0 + k as f32 * 2.0).sin()
                * 0.16
                * t01
                * (1.0 + p.noise * 0.45);
            let y = 0.55 + (1.0 - (t01 - 0.5).abs() * 1.2).max(0.0) * 0.45 + rng.range(-0.12, 0.12);
            pts.push(pr.p([ang.cos() * rr - ang.sin() * wig, y, ang.sin() * rr + ang.cos() * wig]));
        }
        glow_poly(painter, &pts, false, (1.25 * lw).max(0.7), base, 0.74 * gain * fade);
    }
    }

    // 6 · 中心虚空裂隙：先画辉光与暗球，再画亮边
    if p.has_layer(6) {
    let mut sp = Sprites::new(tex);
    let (orb, f) = pr.pt(0.0, 1.02, 0.0);
    let orb_r = r0 * pr.ppm * 0.19 * f * (0.85 + 0.15 * grow);
    let beat = 0.78 + 0.22 * (t * 9.0).sin();
    sp.glow_s(orb, orb_r * 3.2, orb_r * 3.2, col_a(base, 0.32 * gain * beat * fade));
    sp.flare_s(orb, orb_r * 3.4, 0.2 + t * 0.4, col_a(hot, 0.62 * gain * beat * fade));
    sp.emit(painter);
    painter.circle_filled(orb, orb_r, col_a(void_c, 0.96));
    painter.circle_stroke(orb, orb_r, Stroke::new((2.0 * lw).max(1.0), col_a(hot, 0.9 * gain * fade)));
    painter.circle_stroke(orb, orb_r * 1.28, Stroke::new((0.9 * lw).max(0.55), col_a(base, 0.55 * gain * fade)));
    }

    // 7 · 能量飞刃 / 火花 + 8 · 暗碎片 + 9 · 飘升余烬
    let mut sp = Sprites::new(tex);
    if p.has_layer(7) {
    let n_streak = cnt(live, mini, 0.85, 26, 92);
    for i in 0..n_streak {
        let mut rng = Rng::new(i as u32 * 229 + 13);
        let ang = rng.range(0.0, std::f32::consts::TAU);
        let up = rng.range(-0.1, 0.9);
        let h = rng.range(0.35, 1.0);
        let horiz = (1.0 - up * up).max(0.0).sqrt();
        let spd = p.speed_p.max(0.8) * rng.range(0.7, 1.35);
        let dist = spd * 0.36 * ex + r0 * 0.15;
        let (sx, sz) = shape_xz(p.shape, ang, horiz * dist, 0.75);
        let x = sx;
        let z = sz;
        let y = 0.82 + up * dist * 0.8 - 0.22 * u * u;
        let (pos, f) = pr.pt(x, y, z);
        let (px0, pz0) = shape_xz(p.shape, ang, horiz * dist * 0.82, 0.75);
        let (prev, _) = pr.pt(
            px0,
            0.82 + up * dist * 0.8 * 0.82 - 0.22 * ((u - 0.08).max(0.0)).powi(2),
            pz0,
        );
        let dir = (pos - prev).normalized();
        let env = smoothstep(0.0, 0.1, u) * (1.0 - u).powf(1.3) * fade.max(0.3);
        let tw = 0.6 + 0.4 * (t * 21.0 + i as f32 * 2.3).sin();
        let len = (0.16 + 0.35 * p.trail.clamp(0.0, 1.0) + 0.2 * h) * pr.ppm * f;
        let w = ((0.026 + 0.02 * h) * pr.ppm * f).max(0.9);
        let c = mix3(hot, base, (0.25 + 0.55 * h).min(1.0));
        sp.streak_s(pos, dir, len, w, col_a(c, env * tw * 0.9 * gain));
        sp.glow_s(pos, w * 2.6, w * 2.6, col_a(c, env * tw * 0.5 * gain));
    }
    }
    // 8 · 飘升品红余烬
    if p.has_layer(8) {
    for i in 0..cnt(live, mini, 0.35, 12, 38) {
        let h1 = hash_u(i as u32 * 233 + 17);
        let h2 = hash_u(i as u32 * 239 + 19);
        let ph = frac(u * 1.5 + i as f32 * 0.618 + h1 * 0.2);
        let ang = h1 * 6.28 + t * 0.6;
        let rr = r0 * (0.3 + 0.9 * h2) * (0.4 + 0.6 * ex);
        let (ex0, ez0) = shape_xz(p.shape, ang, rr, 0.7);
        let (pos, f) = pr.pt(ex0, 0.15 + ph * 1.9, ez0);
        let env = (std::f32::consts::PI * ph).sin().powf(0.7) * fade;
        let tw = 0.5 + 0.5 * (t * 13.0 + h1 * 16.0).sin();
        let sz = ((0.022 + 0.022 * h2) * pr.ppm * f).max(0.9);
        sp.glow_s(pos, sz * 3.0, sz * 3.0, col_a(base, 0.32 * env * tw * gain));
        sp.glow_s(pos, sz, sz, col_a(hot, 0.75 * env * tw * gain));
    }
    }
    sp.emit(painter);

    // 9 · 漂浮暗碎片
    if p.has_layer(9) {
    let n_sh = if mini { 5 } else { 12 };
    let mut shards = Vec::new();
    for i in 0..n_sh {
        let mut rng = Rng::new(i as u32 * 241 + 23);
        let ang = rng.range(0.0, std::f32::consts::TAU);
        let rr = r0 * rng.range(0.55, 1.45) * (0.45 + 0.55 * ex);
        let y = 0.25 + rng.range(0.1, 1.55) * ex + 0.25 * u;
        let (shx, shz) = shape_xz(p.shape, ang, rr, 0.75);
        let (pos, f) = pr.pt(shx, y, shz);
        let size = (0.045 + 0.065 * rng.f()) * pr.ppm * f;
        let rot = t * rng.range(0.8, 2.0) * rng.signed() + rng.range(0.0, 6.28);
        let (s, c) = rot.sin_cos();
        let pts = vec![
            pos + vec2(size * 1.3 * c, size * 1.3 * s),
            pos + vec2(-size * 0.7 * c - size * 0.7 * s, -size * 0.7 * s + size * 0.7 * c),
            pos + vec2(-size * 0.7 * c + size * 0.7 * s, -size * 0.7 * s - size * 0.7 * c),
        ];
        shards.push((rr * ang.sin() + y * 0.1, pts, i % 2 == 0));
    }
    shards.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, pts, rim) in shards {
        screen_poly(
            painter,
            &pts,
            col_a(void_c, 0.92 * (0.4 + 0.6 * fade)),
            col_a(if rim { hot } else { base }, 0.78 * gain * fade),
            (1.1 * lw).max(0.65),
        );
    }
    }
}

// ══════════════════════════════════════════════════════════════════
// 对外入口
// ══════════════════════════════════════════════════════════════════

/// 特效预览视口：天空 / 地面网格 / 舞台、前后景分层配方、暗角。
#[allow(dead_code)]
pub fn vfx_viewport(
    painter: &Painter,
    rect: Rect,
    _theme: &ui_kit::theme::Theme,
    p: &VfxParams,
    t: f32,
    stage: usize,
) {
    let tex = vfx_textures(painter.ctx());
    ui_kit::widgets::vgradient(
        painter,
        rect,
        Color32::from_rgb(0x13, 0x10, 0x0E),
        Color32::from_rgb(0x05, 0x04, 0x04),
    );
    let pr = build_proj(rect, STAGE_CAM, false);
    draw_sky(painter, rect, &pr);
    draw_floor_plane(painter, rect, &pr, p);
    // 第 53 轮：地面互动动效（单特效预览）
    if p.floor_fx & 3 != 0 {
        draw_ground_feedback_cropped(painter, &pr, p, t);
    }
    // 背景氛围光：以特效站立处为中心
    let mut sp = Sprites::new(&tex);
    let gain = (p.brightness / 1.4).clamp(0.5, 1.5);
    let (amb, af) = pr.pt(0.0, 1.0, 0.0);
    sp.glow_s(
        amb,
        2.6 * pr.ppm * af,
        1.7 * pr.ppm * af,
        col_a(p.graded(), 0.075 * gain),
    );
    sp.emit(painter);
    draw_effect(painter, &pr, p, t, &tex, 0, "", TexSheetCfg::default());
    draw_stage_actor(painter, &pr, p, stage);
    draw_effect(painter, &pr, p, t, &tex, 1, "", TexSheetCfg::default());
    draw_vignette(painter, rect, false);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::ZERO,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 14)),
        egui::StrokeKind::Inside,
    );
}

/// 特效库缩略图：和主视口同一套配方（同一机位角度、俯视），按卡片尺寸降 LOD、去舞台与暗角。
pub fn vfx_thumb(painter: &Painter, rect: Rect, p: &VfxParams, t: f32) {
    let tex = vfx_textures(painter.ctx());
    ui_kit::widgets::vgradient(
        painter,
        rect,
        Color32::from_rgb(0x17, 0x13, 0x10),
        Color32::from_rgb(0x07, 0x06, 0x05),
    );
    let pr = build_proj(
        rect,
        StageCam {
            dist: 3.45,
            target_y: 1.15,
            ..STAGE_CAM
        },
        true,
    );
    // 缩略图永远居中、原始大小（不跟着片段的移动 / 缩放跑）
    let mut pp = *p;
    pp.ox = 0.0;
    pp.oz = 0.0;
    pp.scale = 1.0;
    let mut sp = Sprites::new(&tex);
    let gain = (pp.brightness / 1.4).clamp(0.5, 1.5);
    let (amb, _) = pr.pt(0.0, 1.0, 0.0);
    sp.glow_s(
        amb,
        rect.width() * 0.62,
        rect.height() * 0.62,
        col_a(pp.graded(), 0.10 * gain),
    );
    sp.emit(painter);
    draw_effect(painter, &pr, &pp, t, &tex, 0, "", TexSheetCfg::default());
    draw_effect(painter, &pr, &pp, t, &tex, 1, "", TexSheetCfg::default());
    draw_vignette(painter, rect, true);
}

/// 参数关键帧（第 40 轮）：prop 0 强度 · 1 大小 · 2 色相 · 3 亮度；t = 相对片段起点的秒。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Keyframe {
    pub prop: u8,
    pub t: f32,
    pub v: f32,
}

/// 关键帧线性插值：两端外保持首 / 尾值，中间按时间线性过渡；该属性没有关键帧时返回 None。
pub fn key_frame_value(keys: &[Keyframe], prop: u8, local: f32) -> Option<f32> {
    let mut pts: Vec<(f32, f32)> = keys
        .iter()
        .filter(|k| k.prop == prop && k.t.is_finite() && k.v.is_finite())
        .map(|k| (k.t, k.v))
        .collect();
    if pts.is_empty() {
        return None;
    }
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if local <= pts[0].0 {
        return Some(pts[0].1);
    }
    for w in pts.windows(2) {
        if local <= w[1].0 {
            let span = w[1].0 - w[0].0;
            let u = if span > 1e-5 { (local - w[0].0) / span } else { 1.0 };
            return Some(w[0].1 + (w[1].1 - w[0].1) * u);
        }
    }
    Some(pts.last().map(|p| p.1).unwrap_or(1.0))
}

/// 时间线上的一个特效组件片段。
#[derive(Clone)]
pub struct RenderClip {
    pub params: VfxParams,
    pub start: f32,
    pub dur: f32,
    /// 从特效自身时间轴的哪个位置开始播（左侧裁剪 / 分割出的右侧片段 > 0）。
    pub offset: f32,
    /// 淡入 / 淡出时长（秒，0 = 只留 60 ms 硬边打底）。
    pub fade_in: f32,
    pub fade_out: f32,
    /// 片段内部播放速度（倍，1.0 = 原速）：喂给特效自身时间轴的时间 = offset + local × speed。
    pub speed: f32,
    /// 速度曲线（第 36 轮）：0 匀速 · 1 渐快 · 2 渐慢 · 3 缓入缓出。
    pub curve: u8,
    /// 倒放（第 36 轮）：true = 从片段末尾的特效时间倒着播回开头。
    pub reverse: bool,
    /// 淡入淡出曲线（第 38 轮）：0 平滑 · 1 线性 · 2 缓起 · 3 缓落（淡入用；淡出没单独设时也用它）。
    pub fade_curve: u8,
    /// 第 40 轮：淡出独立曲线（None = 跟随 fade_curve）。
    pub fade_out_curve: Option<u8>,
    /// 第 40 轮：参数关键帧（强度 / 大小 / 色相 / 亮度）。
    pub keys: Vec<Keyframe>,
    /// 第 56 轮：分层视图里被隐藏 / 被「仅看此层」排除的片段不参与渲染与点选。
    pub hidden: bool,
    /// 第 78 轮 · 换贴图：用户指定 PNG 路径（空 = 用原材质）。只作用于这个片段。
    pub tex_override: String,
    /// 第 79 轮 · 自定义贴图的序列帧图集配置（1×1 / 0 fps = 整张静态；GIF 动图不受它影响）。
    pub tex_sheet: TexSheetCfg,
}

/// 淡入淡出曲线：把淡入 / 淡出进度 `u`（0–1）映射到权重（0–1）。
/// - 0 平滑：u²(3 − 2u)（默认，头尾都很柔）
/// - 1 线性：u（匀速渐显 / 渐隐）
/// - 2 缓起：u²（开头很淡、越往后越快亮起来）
/// - 3 缓落：2u − u²（开头很快亮、尾巴慢慢收）
pub fn fade_curve_progress(curve: u8, u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    match curve {
        1 => u,
        2 => u * u,
        3 => 2.0 * u - u * u,
        _ => u * u * (3.0 - 2.0 * u),
    }
}

/// 片段淡入淡出权重（0–1，默认平滑曲线）：头尾各留 60 ms 硬边打底，两头取较小值。
#[cfg_attr(not(test), allow(dead_code))]
pub fn clip_fade_weight(dur: f32, local: f32, fade_in: f32, fade_out: f32) -> f32 {
    clip_fade_weight_c(dur, local, fade_in, fade_out, 0)
}

/// 第 38 轮：带淡入淡出曲线的权重（0–1）。淡入按 `curve(local/fi)` 爬升，
/// 淡出按 `curve((dur-local)/fo)` 的补（同一曲线反过来量「还剩多少」），两头取较小值。
pub fn clip_fade_weight_c(dur: f32, local: f32, fade_in: f32, fade_out: f32, curve: u8) -> f32 {
    clip_fade_weight_2(dur, local, fade_in, fade_out, curve, curve)
}

/// 第 40 轮：淡入 / 淡出各用一条曲线（可混搭，如淡入「缓起」+ 淡出「缓落」）。
pub fn clip_fade_weight_2(
    dur: f32,
    local: f32,
    fade_in: f32,
    fade_out: f32,
    in_curve: u8,
    out_curve: u8,
) -> f32 {
    let fi = fade_in.max(0.06).max(1e-4);
    let fo = fade_out.max(0.06).max(1e-4);
    fade_curve_progress(in_curve, local / fi).min(fade_curve_progress(out_curve, (dur - local) / fo))
}

/// 速度曲线：把片段进度 `u`（0–1）映射到「已播放的特效时间比例」F(u)。
/// 每条曲线的平均速度都是 1（F(1)=1，整段跨过的特效时间 = 速度 × 时长不变），只是分布不同：
/// - 0 匀速：F(u) = u
/// - 1 渐快：速度从 0.3× 线性升到 1.7× → F(u) = 0.3u + 0.7u²
/// - 2 渐慢：速度从 1.7× 线性降到 0.3× → F(u) = 1.7u − 0.7u²
/// - 3 缓入缓出：两头慢（0×→1.5×→0×）→ F(u) = u²(3 − 2u)
pub fn curve_progress(curve: u8, u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    match curve {
        1 => 0.3 * u + 0.7 * u * u,
        2 => 1.7 * u - 0.7 * u * u,
        3 => u * u * (3.0 - 2.0 * u),
        _ => u,
    }
}

/// 片段内部 `local` 秒处喂给特效自身时间轴的时间（第 34 轮：offset + local × 速度；非法速度按原速）。
/// 第 36 轮：带速度曲线与倒放——先按曲线把进度 u = local/dur 折成 F(u)，再乘 速度 × 时长；
/// 倒放时取 1 − F(u)，从窗口末尾倒着走回 offset。
pub fn clip_effect_time(c: &RenderClip, local: f32) -> f32 {
    let speed = if c.speed.is_finite() {
        c.speed.clamp(0.0, 16.0)
    } else {
        1.0
    };
    let dur = c.dur.max(0.0);
    let u = if dur > 1e-6 { local / dur } else { 0.0 };
    let f = curve_progress(c.curve, u);
    let adv = if c.reverse { 1.0 - f } else { f };
    c.offset + speed * dur * adv
}

/// 合成预览：按时间段叠加多个组件片段，各自只画自己的层，按片段淡入淡出加权。
#[allow(clippy::too_many_arguments)]
pub fn vfx_viewport_clips(
    painter: &Painter,
    rect: Rect,
    _theme: &ui_kit::theme::Theme,
    base: &VfxParams,
    clips: &[RenderClip],
    t: f32,
    stage: usize,
    cam: VfxCam,
) {
    let tex = vfx_textures(painter.ctx());
    ui_kit::widgets::vgradient(
        painter,
        rect,
        Color32::from_rgb(0x13, 0x10, 0x0E),
        Color32::from_rgb(0x05, 0x04, 0x04),
    );
    let pr = build_proj(rect, stage_cam(cam), false);
    draw_sky(painter, rect, &pr);
    draw_floor_plane(painter, rect, &pr, base);
    let mut sp = Sprites::new(&tex);
    let gain = (base.brightness / 1.4).clamp(0.5, 1.5);
    let (amb, af) = pr.pt(0.0, 1.0, 0.0);
    sp.glow_s(
        amb,
        2.6 * pr.ppm * af,
        1.7 * pr.ppm * af,
        col_a(base.graded(), 0.075 * gain),
    );
    sp.emit(painter);

    let active = |c: &RenderClip, out: &mut VfxParams| -> Option<f32> {
        if c.hidden || t < c.start || t > c.start + c.dur {
            return None;
        }
        let local = t - c.start;
        *out = c.params.clone();
        let out_cv = c.fade_out_curve.unwrap_or(c.fade_curve);
        out.gain_mul = clip_fade_weight_2(c.dur, local, c.fade_in, c.fade_out, c.fade_curve, out_cv)
            * c.params.gain_mul.clamp(0.0, 1.0);
        // 第 40 轮：参数关键帧（强度乘权重 · 大小乘缩放 · 色相加偏移 · 亮度乘亮度）
        if let Some(v) = key_frame_value(&c.keys, 0, local) {
            out.gain_mul *= v.clamp(0.0, 1.0);
        }
        if let Some(v) = key_frame_value(&c.keys, 1, local) {
            out.scale *= v.clamp(0.05, 4.0);
        }
        if let Some(v) = key_frame_value(&c.keys, 2, local) {
            out.hue += v;
        }
        if let Some(v) = key_frame_value(&c.keys, 3, local) {
            out.brightness *= v.clamp(0.0, 4.0);
        }
        // 第 34 轮：片段内部速度（1.0 = 原速）只缩放喂给特效自身时间轴的时间，时间线位置 / 时长不变
        Some(clip_effect_time(c, local))
    };

    // 当前时刻生效的片段（只算一次；地面反馈 / 前后景共用）
    let mut active_now: Vec<(VfxParams, f32, &str, TexSheetCfg)> = Vec::new();
    for c in clips {
        let mut p = base.clone();
        if let Some(local) = active(c, &mut p) {
            active_now.push((p, local, c.tex_override.as_str(), c.tex_sheet.clamped()));
        }
    }
    // 第 53 轮：地面互动动效（同一特效多层只画一次，放在所有特效层之前、人物之后仍可见）
    let mut seen_floor = std::collections::HashSet::new();
    for (p, local, _, _) in &active_now {
        if p.floor_fx & 3 != 0 {
            let sig = floor_fx_sig(p, *local);
            if seen_floor.insert(sig) {
                draw_ground_feedback_cropped(painter, &pr, p, *local);
            }
        }
    }
    for (p, local, tex_override, tex_sheet) in &active_now {
        draw_effect(painter, &pr, p, *local, &tex, 0, tex_override, *tex_sheet);
    }
    draw_stage_actor(painter, &pr, base, stage);
    for (p, local, tex_override, tex_sheet) in &active_now {
        draw_effect(painter, &pr, p, *local, &tex, 1, tex_override, *tex_sheet);
    }
    draw_vignette(painter, rect, false);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::ZERO,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 14)),
        egui::StrokeKind::Inside,
    );
}

/// 一个片段在视口里的近似命中几何（点选 / 分层框共用）。
#[derive(Clone, Copy)]
struct ClipGeom {
    flat: bool,
    external: bool,
    cpt: Pos2,
    top: Pos2,
    rx: f32,
    ry: f32,
    rect: Rect,
}

impl ClipGeom {
    fn hit(&self, pointer: Pos2) -> bool {
        if self.flat {
            let nx = (pointer.x - self.cpt.x) / self.rx;
            let ny = (pointer.y - self.cpt.y) / self.ry;
            nx * nx + ny * ny <= 1.0
        } else if self.external {
            // 外部特效按整体外接范围做近似命中（椭圆）
            let nx = (pointer.x - self.cpt.x) / self.rx;
            let yc = (self.cpt.y + self.top.y) * 0.5;
            let yh = ((self.cpt.y - self.top.y).abs() * 0.5).max(self.ry * 1.2);
            nx * nx + ((pointer.y - yc) / yh).powi(2) <= 1.0
        } else {
            // 内置层按「从地面立到顶」的竖柱判
            let dx = (pointer.x - self.cpt.x) / self.rx;
            pointer.y <= self.cpt.y + 8.0
                && pointer.y >= self.top.y - 4.0
                && dx.abs() <= 1.0
        }
    }
}

/// 第 69 轮：内容拆分（uv_crop）后把层命中几何 / 高亮轮廓 / Gizmo 包围盒按保留的屏幕半区收缩。
fn crop_clip_geom(g: ClipGeom, crop: [f32; 4]) -> ClipGeom {
    let cr = clamp_uv_crop(crop);
    if uv_crop_is_full(cr) {
        return g;
    }
    let r = g.rect;
    let w = r.width().max(1e-3);
    let h = r.height().max(1e-3);
    let du = (cr[2] - cr[0]).clamp(0.02, 1.0);
    let dv = (cr[3] - cr[1]).clamp(0.02, 1.0);
    let map_x = |x: f32| r.left() + w * (cr[0] + ((x - r.left()) / w).clamp(0.0, 1.0) * du);
    let map_y = |y: f32| r.top() + h * (cr[1] + ((y - r.top()) / h).clamp(0.0, 1.0) * dv);
    let rect = Rect::from_min_max(
        pos2(r.left() + w * cr[0], r.top() + h * cr[1]),
        pos2(r.left() + w * cr[2], r.top() + h * cr[3]),
    );
    ClipGeom {
        flat: g.flat,
        external: g.external,
        cpt: pos2(map_x(g.cpt.x), map_y(g.cpt.y)),
        top: pos2(map_x(g.top.x), map_y(g.top.y)),
        rx: (g.rx * du).max(8.0),
        ry: (g.ry * dv).max(8.0),
        rect,
    }
}

fn clip_geom(pr: &Proj, c: &RenderClip) -> Option<ClipGeom> {
    let pc = &c.params;
    let layer = pc.layers.trailing_zeros() as usize;
    let epr = pr.with_effect(pc);
    let (cpt, _) = epr.pt(0.0, 0.0, 0.0);
    if pc.kind >= 8 {
        let (flat, r_world, h_world) = {
            let l = crate::vfx_lib::lib();
            let ext = l.effects.get(pc.kind - 8)?;
            if let Some(s) = &ext.sheet {
                let h = if s.flat { 0.04 } else { (s.world * 0.95).clamp(0.6, 2.8) };
                (s.flat, (s.world * 0.5).clamp(0.4, 2.6), h)
            } else {
                let mut r = 0.5f32;
                let mut max_y = 1.0f32;
                for ly in &ext.layers {
                    for q in [ly.p0, ly.p1] {
                        r = r.max((q[0].abs() + q[2].abs()) * 0.7 + 0.3);
                        max_y = max_y.max(q[1] + 0.5);
                    }
                    r = r.max(ly.s0[0].abs().max(ly.s0[1].abs()) * 0.5);
                }
                let has_flat = ext.defs.iter().any(|d| d.track == 2);
                let only_flat = has_flat && ext.defs.iter().all(|d| d.track == 2);
                (only_flat, r.clamp(0.45, 2.4), if only_flat { 0.0 } else { max_y.clamp(1.0, 3.2) })
            }
        };
        let (pxr, _) = epr.pt(r_world, 0.0, 0.0);
        let (pzr, _) = epr.pt(0.0, 0.0, r_world);
        let rx = (pxr.x - cpt.x).abs().max(14.0);
        let ry = (pzr.y - cpt.y).abs().max(rx * 0.32);
        let (top, _) = epr.pt(0.0, h_world, 0.0);
        let (minx, maxx) = (cpt.x.min(top.x) - rx, cpt.x.max(top.x) + rx);
        let (miny, maxy) = (cpt.y.min(top.y) - ry, cpt.y.max(top.y) + ry);
        return Some(crop_clip_geom(
            ClipGeom {
                flat,
                external: true,
                cpt,
                top,
                rx,
                ry,
                rect: Rect::from_min_max(pos2(minx, miny), pos2(maxx, maxy)),
            },
            pc.uv_crop,
        ));
    }
    let def = layer_def(pc.kind, layer)?;
    let name = def.name;
    // 命中区域：地面扁平层用地面椭圆，其余用竖柱
    let flat = def.track == 2 || name.starts_with("地面") || name.contains("天光") || name == "低雾";
    let (r_world, h_world) = if flat {
        let r = if def.track == 2 {
            (0.55 + pc.radius * 1.75).clamp(0.6, 3.2)
        } else {
            (0.45 + pc.radius * 1.3).clamp(0.5, 2.4)
        };
        (r, 0.0)
    } else if pc.kind == 1 {
        ((0.32 + pc.radius * 0.6).clamp(0.35, 1.4), 3.2)
    } else if name.contains('云') {
        ((0.8 + pc.radius).clamp(0.8, 2.2), 3.4)
    } else {
        (
            (0.38 + pc.radius * 0.95).clamp(0.4, 1.8),
            1.65 + pc.speed_p.clamp(0.0, 3.0) * 0.45,
        )
    };
    let (px, _) = epr.pt(r_world, 0.0, 0.0);
    let (pz, _) = epr.pt(0.0, 0.0, r_world);
    let (top, _) = epr.pt(0.0, h_world, 0.0);
    let rx = (px.x - cpt.x).abs().max(14.0);
    let ry = (pz.y - cpt.y).abs().max(rx * 0.32);
    let (minx, maxx) = (cpt.x.min(top.x) - rx, cpt.x.max(top.x) + rx);
    let (miny, maxy) = if flat {
        (cpt.y - ry, cpt.y + ry)
    } else {
        (top.y, cpt.y + 8.0)
    };
    Some(crop_clip_geom(
        ClipGeom {
            flat,
            external: false,
            cpt,
            top,
            rx,
            ry,
            rect: Rect::from_min_max(pos2(minx, miny), pos2(maxx, maxy)),
        },
        pc.uv_crop,
    ))
}

/// 第 57 轮：给「分层」悬停高亮用的层本体近似轮廓（扁平层 = 地面椭圆，竖向层 = 从地面立起的柱体，
/// 外部贴图特效 = 外接范围）。不再给每层画厚矩形框，只按形状做半透明红色高亮。
#[derive(Clone, Copy, Debug)]
pub struct LayerShape {
    pub flat: bool,
    pub external: bool,
    pub cpt: Pos2,
    pub top: Pos2,
    pub rx: f32,
    pub ry: f32,
    pub rect: Rect,
}

impl From<ClipGeom> for LayerShape {
    fn from(g: ClipGeom) -> Self {
        Self {
            flat: g.flat,
            external: g.external,
            cpt: g.cpt,
            top: g.top,
            rx: g.rx,
            ry: g.ry,
            rect: g.rect,
        }
    }
}

/// 第 57 轮：当前时刻所有活跃组件（含已隐藏 / 被孤立的）的层轮廓，供分层高亮与层条使用。
/// 返回顺序与片段表一致（越靠后越上层）。
pub fn vfx_clip_shapes(
    rect: Rect,
    clips: &[RenderClip],
    t: f32,
    cam: VfxCam,
) -> Vec<(usize, LayerShape)> {
    let pr = build_proj(rect, stage_cam(cam), false);
    let mut out = Vec::new();
    for (i, c) in clips.iter().enumerate() {
        if t < c.start || t > c.start + c.dur {
            continue;
        }
        if let Some(g) = clip_geom(&pr, c) {
            if g.rect.intersects(rect) {
                out.push((i, LayerShape::from(g)));
            }
        }
    }
    out
}

/// 第 56 / 57 轮：所有活跃组件的近似外框（只给测试核对范围用；视口分层改用 `vfx_clip_shapes` 的本体轮廓）。
#[cfg(test)]
pub fn vfx_clip_boxes(
    rect: Rect,
    clips: &[RenderClip],
    t: f32,
    cam: VfxCam,
) -> Vec<(usize, Rect)> {
    vfx_clip_shapes(rect, clips, t, cam)
        .into_iter()
        .map(|(i, s)| (i, s.rect))
        .collect()
}

/// 视口点选：指针位置命中的组件片段下标 + 它的近似命中框（给悬停高亮用）。
/// 默认跳过已隐藏 / 非孤立层；多层重叠时取后画的（时间线里靠后的片段 = 更上层）；
/// `cycle_from` 给了当前选中时，重复点击会在这几个候选里逐层往下轮换。
pub fn vfx_pick_clip(
    rect: Rect,
    clips: &[RenderClip],
    t: f32,
    pointer: Pos2,
    cycle_from: Option<usize>,
    cam: VfxCam,
) -> Option<(usize, Rect)> {
    vfx_pick_clip_inner(rect, clips, t, pointer, cycle_from, cam, false)
}

/// 第 56 轮：「分层」模式下点选任意一层（包括已隐藏 / 被孤立排除的层，便于重新点亮）。
pub fn vfx_pick_layer_any(
    rect: Rect,
    clips: &[RenderClip],
    t: f32,
    pointer: Pos2,
    cam: VfxCam,
) -> Option<(usize, Rect)> {
    vfx_pick_clip_inner(rect, clips, t, pointer, None, cam, true)
}

fn vfx_pick_clip_inner(
    rect: Rect,
    clips: &[RenderClip],
    t: f32,
    pointer: Pos2,
    cycle_from: Option<usize>,
    cam: VfxCam,
    include_hidden: bool,
) -> Option<(usize, Rect)> {
    if !rect.contains(pointer) {
        return None;
    }
    let pr = build_proj(rect, stage_cam(cam), false);
    let mut cands: Vec<(usize, Rect)> = Vec::new();
    for (i, c) in clips.iter().enumerate() {
        if !include_hidden && c.hidden {
            continue;
        }
        if t < c.start || t > c.start + c.dur {
            continue;
        }
        if let Some(g) = clip_geom(&pr, c) {
            if g.hit(pointer) {
                cands.push((i, g.rect));
            }
        }
    }
    if cands.is_empty() {
        return None;
    }
    // 越靠后画的越在上层；当前选中的正好在候选里 → 轮换到它下面那一层（栈底兜回最上层）
    if let Some(cur) = cycle_from {
        if let Some(pos) = cands.iter().position(|(i, _)| *i == cur) {
            let n = cands.len();
            return Some(cands[(pos + n - 1) % n].clone());
        }
    }
    cands.last().cloned()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s43_render_blend_modes_and_ext_tint_are_visible() {
        // 加色 = 原样
        assert_eq!(apply_blend([100, 150, 200], 0.5, 0), ([100, 150, 200], 0.5));
        // 滤色：三通道亮度抬升、透明略增
        let (rgb1, a1) = apply_blend([100, 150, 200], 0.5, 1);
        assert!(rgb1[0] > 100 && rgb1[1] > 150 && rgb1[2] > 200 && a1 > 0.5);
        // 叠加：暗部更暗、亮部更亮、透明提升
        let (rgb2, a2) = apply_blend([200, 64, 128], 0.5, 2);
        assert!(rgb2[0] > 200 && rgb2[1] < 64 && a2 > 0.5);
        // 正常：抬暗部 + 更实
        let (rgb3, a3) = apply_blend([60, 90, 120], 0.5, 3);
        assert!(rgb3[0] > 60 && rgb3[2] > 120 && a3 > 0.5);

        // col_a 读当前层的 BlendGuard：切模式后输出跟着变，恢复后回到原样
        // （Color32 内部是预乘 alpha，比较未乘回的原色 / 透明度要用 to_srgba_unmultiplied）
        {
            let _g = BlendGuard::set(1);
            let [r, g, b, a] = col_a([100, 150, 200], 0.5).to_srgba_unmultiplied();
            assert!(r > 100 && g > 150 && b > 200 && a > 128);
        }
        let c0 = col_a([100, 150, 200], 0.5);
        // 预乘 / 反预乘各有一轮 8 位取整，允许 ±1 误差
        let u = c0.to_srgba_unmultiplied();
        assert!(
            (u[0] as i32 - 100).abs() <= 1
                && (u[1] as i32 - 150).abs() <= 1
                && (u[2] as i32 - 200).abs() <= 1
                && (u[3] as i32 - 128).abs() <= 1,
            "u={u:?}"
        );

        // 高光色（最亮端 l=1.0，§44 起改为按亮度加权）：强度 0 原样；加色层比实体层更靠高光色；NaN 按 0 处理
        let tint = [255, 140, 60];
        let hi = [120, 235, 255];
        assert_eq!(hi_tint_px(tint, hi, 0.0, true, 1.0), tint);
        let add = hi_tint_px(tint, hi, 1.0, true, 1.0);
        let solid = hi_tint_px(tint, hi, 1.0, false, 1.0);
        assert_ne!(add, tint);
        assert!(add[2] > solid[2], "加色层应比实体层更偏蓝高光");
        assert!(solid[2] > tint[2], "实体层也应被高光色带动");
        assert_eq!(hi_tint_px(tint, hi, f32::NAN, true, 1.0), tint);
    }

    #[test]
    fn s44_highlight_tint_only_touches_bright_pixels() {
        // 权重曲线：暗部 0、白热 1、中间平滑过渡
        assert_eq!(hi_weight(0.30), 0.0);
        assert_eq!(hi_weight(0.55), 0.0);
        assert_eq!(hi_weight(0.95), 1.0);
        assert!((hi_weight(0.75) - 0.5).abs() < 0.02, "中点 {}", hi_weight(0.75));
        assert!(hi_weight(0.70) < hi_weight(0.90));

        // 同一颜色：亮部比中亮部更靠高光色；加色层比实体层更靠高光色
        let hi = [120, 235, 255];
        let white = [255, 255, 255];
        let full = hi_tint_px(white, hi, 1.0, true, 1.0);
        let mid = hi_tint_px(white, hi, 1.0, true, 0.70);
        assert!(full != white && mid != white && full != mid);
        assert!(
            (full[0] as i32 - hi[0] as i32).abs() < (mid[0] as i32 - hi[0] as i32).abs(),
            "亮部应比中亮部更接近高光色 full={full:?} mid={mid:?}"
        );

        // 贴图逐像素染色：
        // 0: 白芯（α=1，预乘亮度 1.0）→ 吃高光色（红通道明显下降，向青偏）
        // 1: 灰白柔边（α=30/255，预乘亮度 0.12）→ 不动
        // 2: 暗橙（亮度 0.31）→ 保留暖色不动
        // 3: 全透明像素 → 不动
        let mut px = vec![
            255, 255, 255, 255, // 白芯
            255, 255, 255, 30, // 低 alpha 柔边
            140, 60, 20, 255, // 暗橙
            255, 0, 0, 0, // 全透明
        ];
        tint_hi_pixels(&mut px, hi, 1.0, true);
        assert!(px[0] < 220 && px[2] >= 250, "白芯应变青: {:?}", &px[0..4]);
        assert_eq!(&px[4..8], &[255, 255, 255, 30], "低 alpha 柔边不该变色");
        assert_eq!(&px[8..12], &[140, 60, 20, 255], "暗橙不该变色");
        assert_eq!(&px[12..16], &[255, 0, 0, 0], "全透明像素不该动");

        // 强度 0：整张原样
        let mut px0 = vec![255, 255, 255, 255];
        tint_hi_pixels(&mut px0, hi, 0.0, true);
        assert_eq!(px0, vec![255, 255, 255, 255]);
        // 实体层（add=false）比加色层偏得少：同一白芯
        let mut solid = vec![255, 255, 255, 255];
        tint_hi_pixels(&mut solid, hi, 1.0, false);
        assert!(solid[0] > px[0], "实体层应比加色层保留更多原色 solid={solid:?} add={:?}", &px[0..4]);
    }

    #[test]
    fn s47_middle_drag_pans_camera_so_scene_follows_cursor() {
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 520.0));
        let base = build_proj(rect, STAGE_CAM, false);
        let p0 = base.p([0.0, 1.0, 0.0]); // 相机看的目标点
        // 屏幕往右 / 往下 / 斜着拖：被看的东西跟着鼠标走（方向一致，比例约 1:1）
        for (dx, dy) in [(40.0f32, 0.0f32), (0.0, 30.0), (-24.0, 18.0), (0.0, -22.0)] {
            let (tx, tz) = stage_pan_delta(rect, VfxCam::DEFAULT, dx, dy);
            let pr = build_proj(rect, StageCam { tx, tz, ..STAGE_CAM }, false);
            let p1 = pr.p([0.0, 1.0, 0.0]);
            let (mx, my) = (p1.x - p0.x, p1.y - p0.y);
            assert!((mx - dx).abs() <= dx.abs() * 0.25 + 2.0, "dx {dx}: 实际 {mx}");
            assert!((my - dy).abs() <= dy.abs() * 0.25 + 2.0, "dy {dy}: 实际 {my}");
        }
        // 零位移 = 不动；平移只挪地面目标，地平线高度不变
        assert_eq!(stage_pan_delta(rect, VfxCam::DEFAULT, 0.0, 0.0), (0.0, 0.0));
        let (tx, tz) = stage_pan_delta(rect, VfxCam::DEFAULT, 120.0, -80.0);
        let pr = build_proj(rect, StageCam { tx, tz, ..STAGE_CAM }, false);
        assert!((pr.horizon_y - base.horizon_y).abs() < 1e-3);
        assert!(tx.abs() + tz.abs() > 0.3, "tx {tx} tz {tz}");
    }

    #[test]
    fn s50_cam_orbit_zoom_sanitize_and_persist_roundtrip() {
        // 默认机位
        let d = VfxCam::default();
        assert!(d.is_default());
        // 环绕：横向拖改 yaw、纵向拖改 pitch，并 clamp 在可用俯仰角内
        let c = d.orbit(100.0, 0.0);
        assert!((c.yaw - (d.yaw - 28.0)).abs() < 1e-4, "yaw={}", c.yaw);
        let up = d.orbit(0.0, -200.0);
        assert_eq!(up.pitch, VfxCam::PITCH_MIN);
        let down = d.orbit(0.0, 400.0);
        assert_eq!(down.pitch, VfxCam::PITCH_MAX);
        // yaw 折回 [-180, 180)
        let wrapped = VfxCam { yaw: 400.0, ..d }.sanitize();
        assert!((wrapped.yaw - 40.0).abs() < 1e-4, "yaw={}", wrapped.yaw);
        // 第 67 轮：远近放宽到 0.35 ~ 300 m（只保留几何上下限，不再夹在 2.2~16 m）
        assert_eq!(VfxCam::DIST_MIN, 0.35);
        assert_eq!(VfxCam::DIST_MAX, 300.0);
        let near = d.zoom(-30000.0);
        assert!((near.dist - VfxCam::DIST_MIN).abs() < 1e-4, "dist={}", near.dist);
        let far = d.zoom(30000.0);
        assert!((far.dist - VfxCam::DIST_MAX).abs() < 1e-4, "dist={}", far.dist);
        // 小滚一格不再一下跳很远：指数缩放平滑
        let out = d.zoom(100.0);
        assert!(out.dist > d.dist && out.dist < d.dist * 2.0, "推远一格平滑 dist={}", out.dist);
        let inn = d.zoom(-100.0);
        assert!(inn.dist < d.dist && inn.dist > d.dist * 0.5, "拉近一格平滑 dist={}", inn.dist);
        // 第 67 轮：平移没有边界（拖很远也不会被拉回 ±6 m）
        let panned = d.pan(100.0, -100.0);
        assert_eq!((panned.tx, panned.tz), (100.0, -100.0));
        let far_pan = d.pan(4000.0, -2500.0);
        assert_eq!((far_pan.tx, far_pan.tz), (4000.0, -2500.0), "平移不应有边界");
        let huge = VfxCam { tx: 12345.0, tz: -9876.0, ..d }.sanitize();
        assert_eq!((huge.tx, huge.tz), (12345.0, -9876.0));
        let nan = VfxCam { yaw: f32::NAN, pitch: f32::INFINITY, dist: f32::NAN, tx: f32::NAN, tz: 2.0 }.sanitize();
        assert_eq!((nan.yaw, nan.pitch), (d.yaw, d.pitch));
        assert_eq!((nan.dist, nan.tx), (d.dist, d.tx));
        assert_eq!(nan.tz, 2.0);
        // 旋转后的机位：投影确实转了（同一世界点屏幕 x 变），且拾取 / 平移用同一机位仍能对齐
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 520.0));
        let a = build_proj(rect, STAGE_CAM, false);
        let rot = d.orbit(180.0, 40.0);
        let b = build_proj(rect, stage_cam(rot), false);
        let pa = a.p([0.0, 1.0, 1.5]);
        let pb = b.p([0.0, 1.0, 1.5]);
        assert!((pa.x - pb.x).abs() > 20.0, "旋转后投影应明显变化 ax={} bx={}", pa.x, pb.x);
        // 旋转移位下 stage_px_to_ground 仍让特效跟着鼠标走
        let (wx, wz) = stage_px_to_ground(rect, rot, 30.0, 0.0, 0.0, 0.0, 1.0);
        let (ox, oz) = stage_px_to_ground(rect, rot, -30.0, 0.0, 0.0, 0.0, 1.0);
        assert!((wx + ox).abs() < 1e-3 && (wz + oz).abs() < 1e-3, "左右拖应大致对称");
        // ui.toml 落盘再读回
        let mut st = crate::persist::UiSettings::default();
        assert_eq!(crate::persist::vfx_cam_of(&st), VfxCam::DEFAULT);
        st.vfx_cam_yaw = 66.0;
        st.vfx_cam_pitch = 40.0;
        st.vfx_cam_dist = 8.5;
        st.vfx_cam_tx = 1.25;
        st.vfx_cam_tz = -2.5;
        let text = toml::to_string(&st).unwrap();
        assert!(text.contains("vfx_cam_yaw = 66.0"), "{text}");
        let back: crate::persist::UiSettings = toml::from_str(&text).unwrap();
        let cam = crate::persist::vfx_cam_of(&back);
        assert_eq!(cam, VfxCam { yaw: 66.0, pitch: 40.0, dist: 8.5, tx: 1.25, tz: -2.5 });
    }

    #[test]
    fn s57_cam_alt_orbit_presets_and_axis_snap() {
        let d = VfxCam::DEFAULT;
        // 俯仰范围放宽到 0..89，能真的转到正视图 / 顶视图
        assert_eq!(VfxCam::PITCH_MIN, 0.0);
        assert_eq!(VfxCam::PITCH_MAX, 89.0);
        // 往顶视图转：≥81° 松手吸附顶视图（yaw 归 0，俯仰到 TOP_PITCH）
        let near_top = VfxCam { yaw: 33.0, pitch: 83.0, ..d };
        let (snapped, axis) = near_top.snap_axis();
        assert_eq!(axis, Some(VfxAxis::Top));
        assert_eq!((snapped.yaw, snapped.pitch), (0.0, VfxCam::TOP_PITCH));
        assert_eq!(snapped.view_axis(), Some(VfxAxis::Top));
        // 正视图附近（俯仰 ≤8°、水平角离 0° ≤12°）吸附到正视图
        let near_front = VfxCam { yaw: 8.0, pitch: 4.0, ..d };
        let (snapped, axis) = near_front.snap_axis();
        assert_eq!(axis, Some(VfxAxis::Front));
        assert_eq!((snapped.yaw, snapped.pitch), (0.0, 0.0));
        // 侧视图附近（90°）与背视图附近（180°）也吸附，且保留用户的平移 / 远近
        let side = VfxCam { yaw: 97.0, pitch: 2.0, dist: 8.0, tx: 1.5, tz: -0.5 };
        let (snapped, axis) = side.snap_axis();
        assert_eq!(axis, Some(VfxAxis::Side));
        assert_eq!((snapped.yaw, snapped.pitch, snapped.dist, snapped.tx, snapped.tz), (90.0, 0.0, 8.0, 1.5, -0.5));
        let (_, axis) = VfxCam { yaw: -172.0, pitch: 1.0, ..d }.snap_axis();
        assert_eq!(axis, Some(VfxAxis::Back));
        // 离轴向太远不吸附，保持自由视角
        let free = VfxCam { yaw: 35.0, pitch: 30.0, ..d };
        let (same, axis) = free.snap_axis();
        assert!(axis.is_none());
        assert_eq!(same, free);
        let (_, axis) = VfxCam { yaw: 45.0, pitch: 3.0, ..d }.snap_axis();
        assert!(axis.is_none(), "离 0°/90° 都有 45° 不该吸附");
        // 预设按钮：正 / 顶 / 侧；均保留距离与平移
        let p = VfxCam { dist: 9.0, tx: 2.0, tz: -1.0, ..d };
        assert_eq!(p.preset_front().view_axis(), Some(VfxAxis::Front));
        assert_eq!(p.preset_top().view_axis(), Some(VfxAxis::Top));
        assert_eq!(p.preset_side().view_axis(), Some(VfxAxis::Side));
        assert_eq!(p.preset_top().dist, 9.0);
        assert_eq!(p.preset_top().tx, 2.0);
        // 正视图 / 顶视图投影必须是有限数（不能除零 / NaN）
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 520.0));
        for cam in [p.preset_front(), p.preset_top(), p.preset_side()] {
            let pr = build_proj(rect, stage_cam(cam), false);
            let q = pr.p([0.0, 1.0, 0.0]);
            assert!(q.x.is_finite() && q.y.is_finite(), "cam={cam:?} q={q:?}");
        }
    }

    #[test]
    fn s67_uv_crop_clamps_maps_uv_and_geometry_subrect() {
        assert_eq!(clamp_uv_crop([0.0, 0.0, 1.0, 1.0]), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(clamp_uv_crop([0.5, 0.5, 0.0, 0.0]), [0.0, 0.0, 0.5, 0.5]);
        assert_eq!(clamp_uv_crop([f32::NAN, 0.0, 1.0, 1.0]), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(clamp_uv_crop([0.4, 0.0, 0.41, 1.0]), [0.0, 0.0, 1.0, 1.0]);
        let cell = [0.25, 0.5, 0.75, 1.0];
        let left = apply_uv_crop(cell, [0.0, 0.0, 0.5, 0.5]);
        assert!((left[0] - 0.25).abs() < 1e-6 && (left[2] - 0.5).abs() < 1e-6, "{left:?}");
        assert!((left[1] - 0.5).abs() < 1e-6 && (left[3] - 0.75).abs() < 1e-6, "{left:?}");
        assert!(uv_crop_is_full(UV_CROP_FULL));
        assert!(!uv_crop_is_full([0.0, 0.0, 0.5, 1.0]));
    }

    #[test]
    fn s68_builtin_crop_clip_keeps_requested_screen_half() {
        let view = Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 520.0));
        let big = Rect::from_min_max(pos2(-1e5, -1e5), pos2(1e5, 1e5));
        let pr = build_proj(view, STAGE_CAM, false);
        let full = builtin_crop_clip(&pr, 0, UV_CROP_FULL, big);
        assert!(full.width() > 10.0 && full.height() > 10.0, "full={full:?}");
        // 只留右半：裁剪框左缘落在整框中线，右缘保持原右缘
        let right = builtin_crop_clip(&pr, 0, [0.5, 0.0, 1.0, 1.0], big);
        assert!((right.left() - full.center().x).abs() < 0.01, "right={right:?} full={full:?}");
        assert!((right.right() - full.right()).abs() < 0.01);
        // 只留上半：裁剪框下缘落在整框中线，上缘保持原上缘
        let top = builtin_crop_clip(&pr, 0, [0.0, 0.0, 1.0, 0.5], big);
        assert!((top.bottom() - full.center().y).abs() < 0.01, "top={top:?} full={full:?}");
        assert!((top.top() - full.top()).abs() < 0.01);
        // 只留下半
        let bottom = builtin_crop_clip(&pr, 0, [0.0, 0.5, 1.0, 1.0], big);
        assert!((bottom.top() - full.center().y).abs() < 0.01);
    }

    #[test]
    fn s69_ring_crop_matches_screen_sides_and_keeps_radial_band() {
        use std::f32::consts::{PI, TAU};
        let full_uv = [0.0, 0.0, 1.0, 1.0];
        // 整张：整圈、原半径、原 UV
        let (a0, sweep, ri, ro, uv) = Batch::ring_crop_shape(1.0, 5.0, 0.3, full_uv, UV_CROP_FULL);
        assert!((a0 - 0.3).abs() < 1e-6 && (sweep - TAU).abs() < 1e-4);
        assert!((ri - 1.0).abs() < 1e-6 && (ro - 5.0).abs() < 1e-6);
        assert_eq!(uv, full_uv);
        // 只留右半：屏幕右半圈 -90°..90°，径向整条保留，UV 取后半段
        let (a0, sweep, ri, ro, uv) = Batch::ring_crop_shape(1.0, 5.0, 0.0, full_uv, [0.5, 0.0, 1.0, 1.0]);
        assert!((a0 + PI * 0.5).abs() < 1e-4 && (sweep - PI).abs() < 1e-4, "right a0={a0} sweep={sweep}");
        assert!((ri - 1.0).abs() < 1e-6 && (ro - 5.0).abs() < 1e-6);
        assert!((uv[0] - 0.5).abs() < 1e-6 && (uv[2] - 1.0).abs() < 1e-6);
        // 只留左半：+90°..270°，与右半互补
        let (a0, sweep, _, _, uv) = Batch::ring_crop_shape(1.0, 5.0, 0.0, full_uv, [0.0, 0.0, 0.5, 1.0]);
        assert!((a0 - PI * 0.5).abs() < 1e-4 && (sweep - PI).abs() < 1e-4, "left a0={a0} sweep={sweep}");
        assert!((uv[0] - 0.0).abs() < 1e-6 && (uv[2] - 0.5).abs() < 1e-6);
        // 只留上半：屏幕上方（远侧）半圈 -180°..0°，径向不压窄
        let (a0, sweep, ri, ro, uv) = Batch::ring_crop_shape(1.0, 5.0, 0.0, full_uv, [0.0, 0.0, 1.0, 0.5]);
        assert!((a0 + PI).abs() < 1e-4 && (sweep - PI).abs() < 1e-4, "top a0={a0} sweep={sweep}");
        assert!((ri - 1.0).abs() < 1e-6 && (ro - 5.0).abs() < 1e-6);
        assert!((uv[0] - 0.5).abs() < 1e-6 && (uv[2] - 1.0).abs() < 1e-6);
        // 地面环 +Z 是屏幕上方：只留上半时地面弧中心角应落在 +90°（sin>0），下半落在 -90°
        let gtop = crate::vfx_render::ring_ground_start(a0, sweep, [0.0, 0.0, 1.0, 0.5]);
        assert!((gtop + sweep * 0.5 - PI * 0.5).abs() < 1e-3, "ground top center={}", gtop + sweep * 0.5);
        assert!((gtop - 0.0).abs() < 1e-4);
        // 只留下半：屏幕下方（近侧）半圈 0°..180°
        let (a0, sweep, ri, ro, uv) = Batch::ring_crop_shape(1.0, 5.0, 0.0, full_uv, [0.0, 0.5, 1.0, 1.0]);
        assert!((a0 - 0.0).abs() < 1e-4 && (sweep - PI).abs() < 1e-4, "bottom a0={a0} sweep={sweep}");
        assert!((ri - 1.0).abs() < 1e-6 && (ro - 5.0).abs() < 1e-6);
        assert!((uv[0] - 0.0).abs() < 1e-6 && (uv[2] - 0.5).abs() < 1e-6);
        // 右上 1/4：-90°..0°，只扫 1/4 圈
        let (a0, sweep, _, _, uv) = Batch::ring_crop_shape(1.0, 5.0, 0.0, full_uv, [0.5, 0.0, 1.0, 0.5]);
        assert!((a0 + PI * 0.5).abs() < 1e-4 && (sweep - PI * 0.5).abs() < 1e-4, "right-top a0={a0} sweep={sweep}");
        assert!((uv[0] - 0.5).abs() < 1e-6 && (uv[2] - 0.75).abs() < 1e-6);
        // 图集单元 uv：裁切套在单元内部
        let (_, sweep, _, _, uv) =
            Batch::ring_crop_shape(1.0, 5.0, 0.0, [0.25, 0.5, 0.75, 1.0], [0.0, 0.0, 0.5, 1.0]);
        assert!((sweep - PI).abs() < 1e-4);
        assert!((uv[0] - 0.25).abs() < 1e-6 && (uv[2] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn s69_crop_clip_geom_shrinks_to_kept_screen_half() {
        let g = ClipGeom {
            flat: false,
            external: false,
            cpt: pos2(200.0, 300.0),
            top: pos2(200.0, 100.0),
            rx: 100.0,
            ry: 40.0,
            rect: Rect::from_min_max(pos2(100.0, 100.0), pos2(300.0, 308.0)),
        };
        // 只留右半：包围盒与命中区都收进 200..300，左半打不中
        let right = crop_clip_geom(g, [0.5, 0.0, 1.0, 1.0]);
        assert!((right.rect.left() - 200.0).abs() < 1e-3 && (right.rect.right() - 300.0).abs() < 1e-3);
        assert!((right.rx - 50.0).abs() < 1e-3 && (right.ry - 40.0).abs() < 1e-3);
        assert!(right.hit(pos2(260.0, 200.0)));
        assert!(!right.hit(pos2(140.0, 200.0)));
        // 只留上半：下半打不中
        let top = crop_clip_geom(g, [0.0, 0.0, 1.0, 0.5]);
        assert!((top.rect.bottom() - 204.0).abs() < 1e-3);
        assert!(top.hit(pos2(200.0, 150.0)));
        assert!(!top.hit(pos2(200.0, 280.0)));
    }

    #[test]
    fn s48_gpu_tex_cache_is_byte_budgeted_lru() {
        let ctx = egui::Context::default();
        let mk = |name: &str| {
            ctx.load_texture(
                name,
                ColorImage::new([4, 4], egui::Color32::WHITE),
                TextureOptions::LINEAR,
            )
        };
        let mut c = GpuTexCache::new(1000, usize::MAX);
        c.put(1, mk("a"), 400);
        c.put(2, mk("b"), 400);
        assert_eq!((c.len(), c.bytes()), (2, 800));
        // 用一下 1 号 → 它变成最近用的，2 号变成最久没用的
        assert!(c.get(1).is_some());
        c.put(3, mk("c"), 400); // 800 + 400 > 1000 → 淘汰 2 号
        assert!(c.get(2).is_none(), "最久没用的 2 号应被淘汰");
        assert!(c.get(1).is_some() && c.get(3).is_some());
        assert!(c.bytes() <= 1000, "字节 {} 超预算", c.bytes());
        // 同一 key 重复写入：替换旧句柄，不重复计字节
        c.put(1, mk("a2"), 400);
        assert!(c.bytes() <= 1000);
        assert_eq!(c.len(), 2);
        // 张数上限：最多留 2 张时，最旧的 10 号要先走
        let mut n = GpuTexCache::new(1 << 20, 2);
        n.put(10, mk("x"), 1);
        n.put(11, mk("y"), 1);
        n.put(12, mk("z"), 1);
        assert_eq!(n.len(), 2);
        assert!(n.get(10).is_none() && n.get(11).is_some() && n.get(12).is_some());
        // 高光变体缓存：默认预算按字节 + 张数双上限
        let h = HiTexCache::default();
        assert_eq!(h.0.cap_bytes, HI_TEX_BUDGET);
        assert_eq!(h.0.cap_n, HI_TEX_MAX_N);
        // 高光变体 key 区分贴图号 / 颜色 / 强度档位 / 加色
        let k0 = hi_tex_key(7, [255, 140, 60], 3, true);
        assert_ne!(k0, hi_tex_key(8, [255, 140, 60], 3, true));
        assert_ne!(k0, hi_tex_key(7, [120, 235, 255], 3, true));
        assert_ne!(k0, hi_tex_key(7, [255, 140, 60], 4, true));
        assert_ne!(k0, hi_tex_key(7, [255, 140, 60], 3, false));
    }

    #[test]
    fn s54_floor_color_follows_main_accent_and_desaturation() {
        let mk = |kind: usize, color: [u8; 3], floor_tint: [u8; 3]| VfxParams {
            color,
            hue: 0.0,
            sat: 1.0,
            warm: 0.0,
            ox: 0.0,
            oz: 0.0,
            scale: 1.0,
            rot: 0.0,
            blend: 0,
            hi: DEFAULT_HI,
            hi_amt: 0.0,
            kind,
            layers: 1,
            gain_mul: 1.0,
            dur: 0.8,
            shape: 2,
            radius: 0.45,
            rate: 50.0,
            lifetime: 0.5,
            speed_p: 3.2,
            size: 0.08,
            count: 40.0,
            brightness: 1.6,
            noise: 0.55,
            turbulence: 0.45,
            gravity: -0.05,
            trail: 0.35,
            floor_fx: 3,
            floor_delay: 0.0,
            floor_radius: 2.4,
            floor_power: 1.0,
            floor_tint,
            uv_crop: UV_CROP_FULL,
        };
        // 原生：没设地面色 → 跟随主色（调色后）
        let mut native = mk(1, [255, 150, 60], [0, 0, 0]);
        native.hue = 120.0;
        assert_eq!(native.floor_color(), native.graded());
        assert_ne!(native.floor_color(), [255, 150, 60]);
        // 外部：默认白主色 + 贴图主色 → 用地面色（不是白），且偏灰主色会被提亮提饱和
        let ext = mk(8, [255, 255, 255], [191, 133, 79]);
        let fc = ext.floor_color();
        assert_ne!(fc, [255, 255, 255], "外部特效地面光波不应再是中性白");
        let (h, s, v) = rgb_to_hsv(fc);
        assert!((h - 28.0).abs() < 20.0, "h={h}");
        assert!(s >= 0.45 && v >= 0.9, "s={s} v={v}");
        // 外部：用户改过主色 → 地面跟随主色
        let tinted = mk(8, [80, 160, 255], [191, 133, 79]);
        assert_eq!(tinted.floor_color(), tinted.graded());
        // 外部：没有贴图主色（老数据）→ 退回主色，不崩
        assert_eq!(mk(8, [255, 255, 255], [0, 0, 0]).floor_color(), [255, 255, 255]);
        // 用户把饱和度拉到 0 → 地面一起变灰
        let mut gray = mk(8, [255, 255, 255], [191, 133, 79]);
        gray.sat = 0.0;
        let (_, s2, _) = rgb_to_hsv(gray.floor_color());
        assert!(s2 < 0.05, "s2={s2}");
        // 去重签名要区分地面颜色
        let a = mk(8, [255, 255, 255], [191, 133, 79]);
        let b = mk(8, [255, 255, 255], [103, 194, 239]);
        assert_ne!(floor_fx_sig(&a, 0.2), floor_fx_sig(&b, 0.2));
    }

    #[test]
    fn s53_floor_fx_helpers_clamp_dedupe_and_safe_radius() {
        let mk = || VfxParams {
            color: [255, 150, 60],
            hue: 0.0,
            sat: 1.0,
            warm: 0.0,
            ox: 0.0,
            oz: 0.0,
            scale: 1.0,
            rot: 0.0,
            blend: 0,
            hi: DEFAULT_HI,
            hi_amt: 0.0,
            kind: 1,
            layers: 1,
            gain_mul: 1.0,
            dur: 0.8,
            shape: 2,
            radius: 0.45,
            rate: 50.0,
            lifetime: 0.5,
            speed_p: 3.2,
            size: 0.08,
            count: 40.0,
            brightness: 1.6,
            noise: 0.55,
            turbulence: 0.45,
            gravity: -0.05,
            trail: 0.35,
            floor_fx: 3,
            floor_delay: 0.0,
            floor_radius: 2.4,
            floor_power: 1.0,
            floor_tint: [0, 0, 0],
            uv_crop: UV_CROP_FULL,
        };
        // 夹紧与默认值
        assert_eq!(clamp_floor_fx(255), 3);
        assert_eq!(clamp_floor_fx(2), 2);
        assert_eq!(clamp_floor_delay(f32::NAN), 0.0);
        assert_eq!(clamp_floor_delay(99.0), 3.0);
        assert_eq!(clamp_floor_radius(f32::NAN), DEFAULT_FLOOR_RADIUS);
        assert_eq!(clamp_floor_radius(0.01), 0.6);
        assert_eq!(clamp_floor_power(f32::INFINITY), 1.0);
        assert_eq!(clamp_floor_power(50.0), 2.0);

        // 确定性伪随机：同一 seed 每帧一样，落在 0..1
        for s in 0..32u32 {
            let a = floor_hash(s);
            assert_eq!(a, floor_hash(s));
            assert!((0.0..=1.0).contains(&a));
        }

        // 多层去重签名：同特效多层只差 layers → 同签名；换位置 / 换颜色 / 换时间 → 不同签名
        let p = mk();
        let sig = floor_fx_sig(&p, 0.3);
        let mut q = p.clone();
        q.layers = 2;
        assert_eq!(sig, floor_fx_sig(&q, 0.3), "同一特效不同层应共用一次地面动效");
        let mut q = p.clone();
        q.ox = 1.2;
        assert_ne!(sig, floor_fx_sig(&q, 0.3), "移动后的副本应各自画一份");
        let mut q = p.clone();
        q.color = [80, 200, 255];
        assert_ne!(sig, floor_fx_sig(&q, 0.3));
        let mut q = p.clone();
        q.floor_fx = 1;
        assert_ne!(sig, floor_fx_sig(&q, 0.3));
        assert_ne!(sig, floor_fx_sig(&p, 0.31));

        // 安全半径：默认机位下为正且有限；放大 4 倍后局部安全半径约缩成 1/4
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1440.0, 900.0));
        let pr = build_proj(rect, STAGE_CAM, false);
        let r1 = floor_safe_radius(&pr, 0.0, 0.0);
        assert!(r1.is_finite() && r1 > 1.5 && r1 < 10.0, "r1={r1}");
        let mut zoom = p.clone();
        zoom.scale = 4.0;
        let r4 = floor_safe_radius(&pr.with_effect(&zoom), 0.0, 0.0);
        assert!((r1 / r4 - 4.0).abs() < 0.3, "r1={r1} r4={r4}");

        // 裂纹形状：左 / 右缘成对、宽度从根部到尖端收细、中心亮缝点数量一致
        let pts = [
            [0.0f32, 0.0, 0.0],
            [0.6, 0.0, 0.12],
            [1.2, 0.0, -0.08],
            [1.8, 0.0, 0.05],
        ];
        let (left, right, seam) = floor_crack_shape(&pr, &pts, 0.12, 0.02);
        assert_eq!((left.len(), right.len(), seam.len()), (4, 4, 4));
        let w_at = |i: usize| {
            let dx = left[i][0] - right[i][0];
            let dz = left[i][2] - right[i][2];
            (dx * dx + dz * dz).sqrt()
        };
        assert!(w_at(0) > w_at(3) * 3.0, "根宽 {:.3} 应明显大于尖宽 {:.3}", w_at(0), w_at(3));
        assert!(left.iter().chain(right.iter()).all(|q| q.iter().all(|v| v.is_finite())));
    }

    #[test]
    fn s79_sheet_frame_uv_and_gif_timing() {
        // 4×4 图集 @ 8 fps：0s → 第 0 帧（左上角），0.13s → 第 1 帧；16 帧 @ 8 fps = 2 秒一圈
        let cfg = TexSheetCfg { cols: 4, rows: 4, fps: 8.0, frames: 0 };
        let (i0, uv0) = sheet_frame_uv(cfg, 0.0);
        assert_eq!(i0, 0);
        assert_eq!(uv0, [0.0, 0.0, 0.25, 0.25]);
        let (i1, uv1) = sheet_frame_uv(cfg, 0.13);
        assert_eq!(i1, 1);
        assert!((uv1[0] - 0.25).abs() < 1e-6 && (uv1[2] - 0.5).abs() < 1e-6);
        // 第 5 帧（下标 5）= 第 2 行第 2 列（4 列：5 % 4 = 1，5 / 4 = 1；行优先，左上起）
        let (i5, uv5) = sheet_frame_uv(cfg, 5.0 / 8.0 + 0.01);
        assert_eq!(i5, 5);
        assert!((uv5[0] - 0.25).abs() < 1e-6 && (uv5[1] - 0.25).abs() < 1e-6);
        // 16 帧 @ 8 fps = 2 秒一圈：0.5s → 第 4 帧；1.0s → 第 8 帧；2.0s 回第 0 帧
        assert_eq!(sheet_frame_uv(cfg, 0.51).0, 4);
        assert_eq!(sheet_frame_uv(cfg, 1.0).0, 8);
        let (i_at_2s, _) = sheet_frame_uv(cfg, 2.0);
        assert_eq!(i_at_2s, 0);
        // fps = 0 → 永远第 0 帧（静态）
        let still = TexSheetCfg { cols: 4, rows: 4, fps: 0.0, frames: 0 };
        assert_eq!(sheet_frame_uv(still, 3.3).0, 0);
        // 只用前 6 帧（末行不满）：第 6 帧回卷到第 0 帧
        let partial = TexSheetCfg { cols: 4, rows: 4, fps: 6.0, frames: 6 };
        assert_eq!(sheet_frame_uv(partial, 5.0 / 6.0 + 0.01).0, 5);
        assert_eq!(sheet_frame_uv(partial, 6.0 / 6.0 + 0.01).0, 0);
        // 1×1 不是图集
        assert!(!TexSheetCfg { cols: 1, rows: 1, fps: 12.0, frames: 0 }.is_sheet());

        // GIF 帧延时：0.10 / 0.20 / 0.30 秒 → 总 0.6s 循环
        let delays = [0.10f32, 0.20, 0.30];
        assert_eq!(gif_frame_index(&delays, 0.0), 0);
        assert_eq!(gif_frame_index(&delays, 0.09), 0);
        assert_eq!(gif_frame_index(&delays, 0.10), 1);
        assert_eq!(gif_frame_index(&delays, 0.29), 1);
        assert_eq!(gif_frame_index(&delays, 0.30), 2);
        assert_eq!(gif_frame_index(&delays, 0.59), 2);
        assert_eq!(gif_frame_index(&delays, 0.60), 0);
        assert_eq!(gif_frame_index(&delays, 1.55), 2);
        assert_eq!(gif_frame_index(&[0.1], 0.5), 0);
        assert_eq!(gif_frame_index(&[], 0.5), 0);
    }
}