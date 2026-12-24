//! 特效工作区：特效库 / 预览视口 / 时间轴 / 检视器 / 底栏。
//! 对应参考图（KITANO Studio 特效工作台）的三栏骨架，并补上 hover 即播、
//! 循环预览、scrub、事件标记、在场景中预览。

use crate::app::EditorApp;
use crate::paint;
use crate::persist;
use eframe::egui::{
    self, Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Layout, Rect,
    RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use ui_kit::theme::{Colors, Theme};
use ui_kit::widgets as w;

pub use editor_core::project::TexSheetCfg;

pub const STAGE_NAMES: [&str; 6] = ["灰模人偶", "球体", "平面", "空舞台", "自定义", "半透明"];
pub const SHAPE_NAMES: [&str; 4] = ["球体", "锥体", "盒体", "圆环"];
/// 原生 8 套特效的 key（`kind` 0..8）；外部特效的 key 从打包特效库里取。
pub const KIND_KEYS: [&str; 8] = [
    "fire.effect",
    "lightning.effect",
    "explosion.effect",
    "smoke.effect",
    "snow.effect",
    "magic_circle.effect",
    "heal_aura.effect",
    "shadow_burst.effect",
];
/// 分类名最多几个字（左侧分类栏窄，超出截断）。
pub const CAT_NAME_MAX: usize = 4;
/// 最多能建多少个分类。
pub const MAX_CATEGORIES: usize = 24;

/// 随轨道 / 来源自动归类的分类：按名字识别，不把上千个编号写进分类文件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoCat {
    None,
    /// 按组件轨道（`TRACK_NAMES` 下标）自动归。
    Track(u8),
    /// 引擎转换特效（含它的全部组件）。
    Engine,
    /// 序列帧 / 像素特效（含它的全部组件）。
    Pixel,
    /// 写实风格特效（source = 4）。
    Realistic,
    /// 二次元风格特效（source = 5）。
    Anime,
    /// 风格化特效（source = 6）。
    Stylized,
    /// 实时着色器特效（source = 7，GLSL 程序）。
    Shader,
    /// Godot 4 粒子场景转换（source = 8）。
    Godot,
    /// Unity 粒子系统转换（source = 9）。
    Unity,
    /// UE5 Niagara 文本源转换（source = 10）。
    Unreal,
}

/// 分类名 → 是否自动归类。
pub fn auto_cat(name: &str) -> AutoCat {
    if let Some(t) = paint::TRACK_NAMES.iter().position(|n| *n == name) {
        return AutoCat::Track(t as u8);
    }
    match name {
        "引擎" => return AutoCat::Engine,
        "像素" => return AutoCat::Pixel,
        "写实" => return AutoCat::Realistic,
        "二次元" => return AutoCat::Anime,
        "风格化" => return AutoCat::Stylized,
        "着色器" => return AutoCat::Shader,
        "Godot" => return AutoCat::Godot,
        "Unity" => return AutoCat::Unity,
        "UE" => return AutoCat::Unreal,
        _ => {}
    }
    AutoCat::None
}

/// 来源分类对应的 `source` 值（非来源分类返回 `None`）。
fn auto_cat_source(c: AutoCat) -> Option<u8> {
    match c {
        AutoCat::Engine => Some(1),
        AutoCat::Pixel => None,
        AutoCat::Realistic => Some(4),
        AutoCat::Anime => Some(5),
        AutoCat::Stylized => Some(6),
        AutoCat::Shader => Some(7),
        AutoCat::Godot => Some(8),
        AutoCat::Unity => Some(9),
        AutoCat::Unreal => Some(10),
        _ => None,
    }
}

/// `kind` 对应的稳定 key（原生 8 套 + 外部特效库）。
pub fn key_of_kind(kind: usize) -> &'static str {
    if kind < KIND_KEYS.len() {
        return KIND_KEYS[kind];
    }
    crate::vfx_lib::lib()
        .effects
        .get(kind - KIND_KEYS.len())
        .map(|e| e.key)
        .unwrap_or("")
}

/// 导出文件名前缀：把 key 里的 `:` `/` 空格等换成 `_`，保证任何特效都能安全落盘。
pub fn export_stem(kind: usize) -> String {
    let key = key_of_kind(kind);
    let mut s = String::new();
    for c in key.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
            s.push(c);
        } else if !s.ends_with('_') {
            s.push('_');
        }
    }
    let s = s.trim_matches('_').trim_end_matches(".effect").to_string();
    if s.is_empty() {
        "vfx".to_string()
    } else {
        s.chars().take(72).collect()
    }
}

/// key → `kind`（原生或外部）。
pub fn kind_of_key(key: &str) -> Option<usize> {
    if let Some(i) = KIND_KEYS.iter().position(|k| *k == key) {
        return Some(i);
    }
    crate::vfx_lib::lib()
        .index_of_key(key)
        .map(|i| i + KIND_KEYS.len())
}

/// 一个可自由归类的分类：名字 + 归入其中的组件编号与特效 key（两类都能放，随便分）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VfxCategory {
    pub name: String,
    /// 组件编号 `{特效 key}::{层名}`，见 [`comp_id`]。
    #[serde(default)]
    pub comps: Vec<String>,
    /// 整套特效的 key，见 [`KIND_KEYS`]。
    #[serde(default)]
    pub effects: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct CategoryFile {
    #[serde(default)]
    categories: Vec<VfxCategory>,
}

/// 左侧分类栏的「新建 / 重命名」行内编辑状态。
#[derive(Clone, Debug)]
pub struct CatEdit {
    /// None = 新建；Some(i) = 重命名第 i 个分类。
    pub index: Option<usize>,
    pub buf: String,
    /// 刚打开：下一帧把输入焦点放进输入框。
    pub fresh: bool,
}

/// 组件在全库里的稳定编号：`{特效 key}::{层名}`（例如 `fire.effect::体积火团`）。
pub fn comp_id(kind: usize, layer: usize) -> String {
    let key = key_of_kind(kind);
    let name = paint::layer_def(kind, layer).map(|d| d.name).unwrap_or("");
    format!("{key}::{name}")
}

/// 分类名清洗：去空白 / 控制字符、截到 [`CAT_NAME_MAX`] 个字。
fn clean_cat_name(raw: &str) -> String {
    let t = raw.trim();
    // 自动分类名（Godot / Unity 超过 4 个字）原样保留，不截断。
    if auto_cat(t) != AutoCat::None {
        return t.to_string();
    }
    let s: String = t
        .chars()
        .filter(|c| !c.is_control())
        .take(CAT_NAME_MAX)
        .collect();
    s.trim().to_string()
}

fn is_valid_comp_id(id: &str) -> bool {
    let Some((key, name)) = id.split_once("::") else {
        return false;
    };
    let Some(k) = kind_of_key(key) else {
        return false;
    };
    paint::layers_of(k).iter().any(|d| d.name == name)
}

/// 读盘后的清洗：去空名 / 重名，截断超长名字，剔除已不存在的组件 / 特效编号，最多 [`MAX_CATEGORIES`] 个。
fn sanitize_categories(raw: Vec<VfxCategory>) -> Vec<VfxCategory> {
    let mut out: Vec<VfxCategory> = Vec::new();
    for mut c in raw {
        let name = clean_cat_name(&c.name);
        if name.is_empty() || out.iter().any(|x| x.name == name) {
            continue;
        }
        c.name = name;
        // 自动分类不存清单（上千个组件/特效靠规则实时归），清空冗余条目
        if auto_cat(&c.name) != AutoCat::None {
            c.comps.clear();
            c.effects.clear();
            out.push(c);
            continue;
        }
        let mut comps: Vec<String> = Vec::new();
        for id in c.comps {
            let id = id.trim().to_string();
            if is_valid_comp_id(&id) && !comps.contains(&id) {
                comps.push(id);
            }
        }
        let mut effects: Vec<String> = Vec::new();
        for key in c.effects {
            let key = key.trim().to_string();
            if kind_of_key(&key).is_some() && !effects.contains(&key) {
                effects.push(key);
            }
        }
        c.comps = comps;
        c.effects = effects;
        out.push(c);
        if out.len() >= MAX_CATEGORIES {
            break;
        }
    }
    out
}

/// 第一次打开（还没有分类文件）时的默认分类：组件按 3 条轨道分（光效 / 粒子 / 法阵，按轨道自动归类），
/// 整套特效沿用原来的 6 类 + 「引擎」「像素」两类（按来源自动归类）；之后全部由用户自己改。
pub fn default_categories() -> Vec<VfxCategory> {
    let mut out: Vec<VfxCategory> = paint::TRACK_NAMES
        .iter()
        .map(|n| VfxCategory {
            name: (*n).to_string(),
            comps: Vec::new(),
            effects: Vec::new(),
        })
        .collect();
    for (name, kinds) in [
        ("火焰", &[0usize][..]),
        ("雷电", &[1][..]),
        ("爆炸", &[2, 7][..]),
        ("烟雾", &[3][..]),
        ("雨雪", &[4][..]),
        ("魔法阵", &[5, 6][..]),
    ] {
        out.push(VfxCategory {
            name: name.to_string(),
            comps: Vec::new(),
            effects: kinds.iter().map(|k| KIND_KEYS[*k].to_string()).collect(),
        });
    }
    for name in [
        "引擎", "像素", "写实", "二次元", "风格化", "着色器", "Godot", "Unity", "UE",
    ] {
        out.push(VfxCategory {
            name: name.to_string(),
            comps: Vec::new(),
            effects: Vec::new(),
        });
    }
    out
}

/// 分类文件路径（和 `vfx_presets.toml` 同在本地数据目录）。
pub fn user_categories_path() -> PathBuf {
    persist::data_dir().join("vfx_categories.toml")
}

/// 读分类表：文件不存在 / 读坏了 / 清洗后为空 → 回到默认分类。
pub fn load_categories_from(path: &Path) -> Vec<VfxCategory> {
    let Ok(text) = fs::read_to_string(path) else {
        return default_categories();
    };
    let Ok(file) = toml::from_str::<CategoryFile>(&text) else {
        return default_categories();
    };
    let mut cats = sanitize_categories(file.categories);
    if cats.is_empty() {
        default_categories()
    } else {
        // 老用户的分类文件里还没有「着色器 / Godot / Unity / UE」自动分类 → 逐个补在末尾，不覆盖自定义分类。
        for (want, name) in [
            (AutoCat::Shader, "着色器"),
            (AutoCat::Godot, "Godot"),
            (AutoCat::Unity, "Unity"),
            (AutoCat::Unreal, "UE"),
        ] {
            if !cats.iter().any(|c| auto_cat(&c.name) == want) {
                if cats.len() >= MAX_CATEGORIES {
                    // 优先挪掉末尾的空手动分类，实在没有空分类再放弃追加
                    if let Some(pos) = cats.iter().rposition(|c| {
                        auto_cat(&c.name) == AutoCat::None && c.comps.is_empty() && c.effects.is_empty()
                    }) {
                        cats.remove(pos);
                    } else {
                        continue;
                    }
                }
                cats.push(VfxCategory {
                    name: name.to_string(),
                    comps: Vec::new(),
                    effects: Vec::new(),
                });
            }
        }
        cats
    }
}

/// 写分类表：先写 `.tmp` 再替换，写一半崩了不会把好文件截断。
pub fn save_categories_to(path: &Path, cats: &[VfxCategory]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir).map_err(|e| format!("建目录失败：{e}"))?;
        }
    }
    let text = toml::to_string_pretty(&CategoryFile {
        categories: cats.to_vec(),
    })
    .map_err(|e| format!("序列化失败：{e}"))?;
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, text.as_bytes()).map_err(|e| format!("写文件失败：{e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("替换文件失败：{e}"))
}

/// 第 67 轮 · 主界面「内容拆分」：把材质 / 序列帧切掉一半，只留某一半（相对当前裁切再对半）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropMode {
    KeepLeft,
    KeepRight,
    KeepTop,
    KeepBottom,
}

impl CropMode {
    pub fn label(self) -> &'static str {
        match self {
            CropMode::KeepLeft => "只留左半",
            CropMode::KeepRight => "只留右半",
            CropMode::KeepTop => "只留上半",
            CropMode::KeepBottom => "只留下半",
        }
    }
    /// 在当前裁切矩形上再对半切一次，只保留指定的一半。
    pub fn apply(self, crop: [f32; 4]) -> [f32; 4] {
        let c = crate::vfx_render::clamp_uv_crop(crop);
        let (u0, v0, u1, v1) = (c[0], c[1], c[2], c[3]);
        let mu = (u0 + u1) * 0.5;
        let mv = (v0 + v1) * 0.5;
        let next = match self {
            CropMode::KeepLeft => [u0, v0, mu, v1],
            CropMode::KeepRight => [mu, v0, u1, v1],
            CropMode::KeepTop => [u0, v0, u1, mv],
            CropMode::KeepBottom => [u0, mv, u1, v1],
        };
        // 切完太窄（<3%）时保持原样，外层会提示不能再切
        if next[2] - next[0] < 0.03 || next[3] - next[1] < 0.03 {
            c
        } else {
            next
        }
    }
}

/// 时间线上的一个组件片段：某个特效的某一层，可独立移动 / 裁剪 / 分割 / 复制 / 删除。
/// 第 72 轮：打开整套特效时先只放一个「整套特效」片段（`layer == WHOLE_LAYER`），不自动拆成逐层片段；
/// 用户明确点「拆分为 N 个独立图层」/ 右键组件库点某一层时，才拆成真实逐层片段。
pub const WHOLE_LAYER: usize = usize::MAX;
/// 存档里整套特效片段的 layer 标记（不与真实组件名冲突）。
pub const WHOLE_LAYER_KEY: &str = "*";

#[derive(Clone, Debug)]
pub struct VfxClip {
    pub kind: usize,
    /// 真实层下标；`WHOLE_LAYER` = 整套特效片段（params.layers 为全部层掩码）。
    pub layer: usize,
    pub start: f32,
    pub dur: f32,
    /// 从特效时间轴的哪个位置开始播（左侧裁剪 / 分割右侧片段时递增）。
    pub offset: f32,
    pub params: paint::VfxParams,
    /// 淡入 / 淡出时长（秒，0 = 只留 60 ms 硬边打底）。
    pub fade_in: f32,
    pub fade_out: f32,
    /// 片段内部播放速度（倍）——第 34 轮；1.0 = 原速，0.1–8.0。
    pub speed: f32,
    /// 速度曲线——第 36 轮：0 匀速 · 1 渐快 · 2 渐慢 · 3 缓入缓出。
    pub curve: u8,
    /// 倒放——第 36 轮：true = 从片段末尾的特效时间倒着播回开头。
    pub reverse: bool,
    /// 淡入淡出曲线——第 38 轮：0 平滑 · 1 线性 · 2 缓起 · 3 缓落。
    pub fade_curve: u8,
    /// 第 40 轮：淡出独立曲线（None = 跟随 fade_curve）。
    pub fade_out_curve: Option<u8>,
    /// 第 40 轮：锁定（不能拖动 / 裁剪 / 分割 / 删除）。
    pub locked: bool,
    /// 第 40 轮：打组编号（0 = 未打组）。
    pub group: u32,
    /// 第 40 轮：参数关键帧（强度 / 大小 / 色相 / 亮度，t = 相对片段起点秒）。
    pub keys: Vec<paint::Keyframe>,
    /// 第 78 轮 · 换贴图：用户指定的 PNG 路径（空 = 用原材质）。只替换这一个片段。
    pub tex_override: String,
    /// 第 79 轮 · 自定义贴图的序列帧图集配置（1×1 / 0 fps = 整张静态）。
    pub tex_sheet: TexSheetCfg,
}

/// 第 40 轮：参数关键帧属性（0 强度 · 1 大小 · 2 色相 · 3 亮度）。
pub const KEY_PROP_COUNT: usize = 4;
pub const KEY_PROP_NAMES: [&str; KEY_PROP_COUNT] = ["强度", "大小", "色相", "亮度"];
pub fn key_prop_name(prop: u8) -> &'static str {
    KEY_PROP_NAMES.get(prop as usize).copied().unwrap_or("强度")
}
/// 关键帧属性默认值（没有关键帧时界面数值框显示它）。
pub fn key_prop_default(prop: u8) -> f32 {
    match prop {
        2 => 0.0,
        _ => 1.0,
    }
}
/// 关键帧属性允许范围。
pub fn key_prop_range(prop: u8) -> (f32, f32) {
    match prop {
        0 => (0.0, 1.0),
        1 => (0.05, 4.0),
        2 => (-180.0, 180.0),
        _ => (0.0, 4.0),
    }
}


impl VfxClip {
    /// 第 40 轮：生效的淡出曲线（没单独设就跟随淡入曲线）。
    pub fn out_fade_curve(&self) -> u8 {
        VfxClip::clamp_fade_curve(self.fade_out_curve.unwrap_or(self.fade_curve))
    }
    pub fn clamp_out_fade_curve(c: Option<u8>) -> Option<u8> {
        c.map(VfxClip::clamp_fade_curve)
    }
    pub fn key_count(&self, prop: u8) -> usize {
        self.keys.iter().filter(|k| k.prop == prop).count()
    }
    /// 当前片段在本地时间 `local` 秒处的某属性关键帧取值（没有该属性关键帧 → None）。
    pub fn key_value(&self, prop: u8, local: f32) -> Option<f32> {
        paint::key_frame_value(&self.keys, prop, local)
    }
    pub fn is_whole(&self) -> bool {
        self.layer == WHOLE_LAYER
    }
    pub fn track(&self) -> usize {
        if self.is_whole() {
            return 0;
        }
        paint::layer_def(self.kind, self.layer)
            .map(|d| d.track as usize)
            .unwrap_or(0)
    }
    /// 按语言取组件显示名（`en = true` 取英文名，否则中文名）。
    pub fn layer_name(&self, en: bool) -> &'static str {
        if self.is_whole() {
            return if en { "Whole Effect" } else { "整套特效" };
        }
        paint::layer_def(self.kind, self.layer)
            .map(|d| d.display(en))
            .unwrap_or(if en { "Component" } else { "组件" })
    }
    /// 组件规范原名（不随语言变化，落盘 / 自定义分类 / 匹配按它走）。
    pub fn layer_raw(&self) -> &'static str {
        if self.is_whole() {
            return WHOLE_LAYER_KEY;
        }
        paint::layer_def(self.kind, self.layer)
            .map(|d| d.name)
            .unwrap_or("组件")
    }
    pub fn end(&self) -> f32 {
        self.start + self.dur
    }
    pub fn active_at(&self, t: f32) -> bool {
        t >= self.start && t <= self.end()
    }
    /// 淡入淡出夹紧：都非负，且 fade_in + fade_out ≤ dur（放不下时按比例缩）。
    pub fn clamp_fades(fade_in: f32, fade_out: f32, dur: f32) -> (f32, f32) {
        let dur = dur.max(0.0);
        let mut fi = fade_in.max(0.0);
        let mut fo = fade_out.max(0.0);
        let sum = fi + fo;
        if sum > dur && sum > 1e-6 {
            let k = dur / sum;
            fi *= k;
            fo *= k;
        }
        (fi, fo)
    }
    /// 片段本地时间 `local` 处的淡入淡出权重（与预览渲染同一公式，淡入 / 淡出曲线可各自设置）。
    pub fn fade_gain(&self, local: f32) -> f32 {
        crate::vfx_render::clip_fade_weight_2(
            self.dur,
            local,
            self.fade_in,
            self.fade_out,
            self.fade_curve,
            self.out_fade_curve(),
        )
    }
    /// 第 38 轮：淡入淡出曲线夹到 0–3。
    pub fn clamp_fade_curve(c: u8) -> u8 {
        c.min(3)
    }
    /// 第 38 轮：淡入淡出曲线名（0 平滑 · 1 线性 · 2 缓起 · 3 缓落）。
    pub fn fade_curve_name(c: u8) -> &'static str {
        match c {
            1 => "线性",
            2 => "缓起",
            3 => "缓落",
            _ => "平滑",
        }
    }
    /// 第 38 轮：淡入淡出曲线的一句话说明（悬停提示用）。
    pub fn fade_curve_desc(c: u8) -> &'static str {
        match c {
            1 => "匀速渐显 / 渐隐（权重随时间直线变化）",
            2 => "开头更淡、越往后越快亮起 / 暗下（二次曲线，S 形前半）",
            3 => "开头很快亮起 / 暗下、尾巴慢慢收（二次曲线，S 形后半）",
            _ => "头尾都很柔 · smoothstep S 形曲线（默认）",
        }
    }
    /// 片段播放速度夹到 0.1–8.0 倍，非有限值回 1.0（原速）。
    pub fn clamp_speed(speed: f32) -> f32 {
        if speed.is_finite() {
            speed.clamp(0.1, 8.0)
        } else {
            1.0
        }
    }
    /// 第 36 轮：速度曲线名（0 匀速 · 1 渐快 · 2 渐慢 · 3 缓入缓出）。
    pub fn curve_name(curve: u8) -> &'static str {
        match curve {
            1 => "渐快",
            2 => "渐慢",
            3 => "缓入缓出",
            _ => "匀速",
        }
    }
    /// 第 36 轮：速度曲线的一句话说明（悬停提示用）。
    pub fn curve_desc(curve: u8) -> &'static str {
        match curve {
            1 => "开头慢、结尾快（速度 0.3× → 1.7× 线性加速）",
            2 => "开头快、结尾慢（速度 1.7× → 0.3× 线性减速）",
            3 => "两头慢、中间快（缓入缓出，中段 1.5×）",
            _ => "全程同一个速度",
        }
    }
    pub fn clamp_curve(curve: u8) -> u8 {
        curve.min(3)
    }
    /// 片段时间轴 `local` 秒处喂给特效自身时间轴的时间 = offset + 速度 × 时长 × F(local/时长)；
    /// 倒放时 F 换成 1 − F（与预览渲染同一公式）。
    pub fn effect_time_at(&self, local: f32) -> f32 {
        let sp = VfxClip::clamp_speed(self.speed);
        let dur = self.dur.max(0.0);
        let u = if dur > 1e-6 { local / dur } else { 0.0 };
        let f = paint::curve_progress(self.curve, u).clamp(0.0, 1.0);
        let adv = if self.reverse { 1.0 - f } else { f };
        self.offset + sp * dur * adv
    }
}

/// 「复制多份」的阵列排法。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArrayLayout {
    /// 沿 X 向右排成一排
    Row,
    /// 沿 Z 向远处排成一列
    Column,
    /// 以原片段为圆心围成一圈
    Ring,
}

impl ArrayLayout {
    pub fn title(self) -> &'static str {
        match self {
            Self::Row => "一排",
            Self::Column => "纵列",
            Self::Ring => "环形",
        }
    }
}

/// 片段层叠顺序调整（第 32 轮）：在片段表里挪位置——越靠后渲染越晚、越盖在上面，视口点选也优先命中。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayerOrder {
    /// 往上挪一层（盖到上面）
    Up,
    /// 往下挪一层（压到下面）
    Down,
    /// 置顶：渲染最靠上
    Top,
    /// 置底：渲染最靠下
    Bottom,
}

impl LayerOrder {
    pub fn title(self) -> &'static str {
        match self {
            Self::Up => "上移一层",
            Self::Down => "下移一层",
            Self::Top => "置顶",
            Self::Bottom => "置底",
        }
    }
}

/// 正在拖动的时间线片段（拖动 / 左右裁剪 / 淡入淡出手柄的起始快照）。
#[derive(Clone, Copy)]
pub struct ClipDrag {
    pub clip: usize,
    /// 0 移动 · 1 左边缘裁剪 · 2 右边缘裁剪 · 3 淡入手柄 · 4 淡出手柄 · 5 地面延迟手柄
    pub mode: u8,
    /// 按下时的指针 x：拖动全程按这个像素原点换算，时间线总长被拖长时也不会漂移
    pub x_press: f32,
    /// 按下时冻结的比例：1 像素 = 多少秒
    pub sec_per_px: f32,
    pub start: f32,
    pub dur: f32,
    pub offset: f32,
    /// 按下时的淡入 / 淡出（mode 3 / 4 用）
    pub fade_in: f32,
    pub fade_out: f32,
    /// 按下时地面延迟标记在片段内部的本地秒数（mode 5 用）
    pub floor_local: f32,
}

/// 第 54 轮：地面动效触发时刻在片段内部的本地秒数（把 `floor_delay` 反解到时间线，
/// 兼容片段速度 / 速度曲线 / 倒放；触发点不在片段能播到的范围内时钉在最近的端点）。
fn floor_marker_local(c: &VfxClip) -> f32 {
    let dur = c.dur.max(0.0);
    if dur <= 1e-6 {
        return 0.0;
    }
    let speed = if c.speed.is_finite() { c.speed.clamp(0.0, 16.0) } else { 1.0 };
    let curve = VfxClip::clamp_curve(c.curve);
    let at = |local: f32| -> f32 {
        let u = (local / dur).clamp(0.0, 1.0);
        let f = paint::curve_progress(curve, u);
        let adv = if c.reverse { 1.0 - f } else { f };
        c.offset + speed * dur * adv
    };
    let target = c.offset + paint::clamp_floor_delay(c.params.floor_delay);
    let t0 = at(0.0);
    let t1 = at(dur);
    if !c.reverse {
        if target <= t0 {
            return 0.0;
        }
        if target >= t1 {
            return dur;
        }
    } else {
        if target >= t0 {
            return 0.0;
        }
        if target <= t1 {
            return dur;
        }
    }
    let (mut lo, mut hi) = (0.0f32, dur);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        let v = at(mid);
        let before = if c.reverse { v > target } else { v < target };
        if before {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// 第 54 轮：把时间线片段本地 `local` 秒换算成地面延迟（秒，0..=3，保留两位小数）。
fn floor_delay_at_local(c: &VfxClip, local: f32) -> f32 {
    let dur = c.dur.max(0.0);
    let speed = if c.speed.is_finite() { c.speed.clamp(0.0, 16.0) } else { 1.0 };
    let u = if dur > 1e-6 { (local / dur).clamp(0.0, 1.0) } else { 0.0 };
    let f = paint::curve_progress(VfxClip::clamp_curve(c.curve), u);
    let adv = if c.reverse { 1.0 - f } else { f };
    let d = paint::clamp_floor_delay(speed * dur * adv);
    (d * 100.0).round() / 100.0
}

pub(crate) fn snap_t(v: f32) -> f32 {
    (v * 50.0).round() / 50.0
}

/// 特效工作区撤销栈上限。
pub const VFX_UNDO_MAX: usize = 64;

/// 一步可撤销的合成快照：时间线片段（参数随片段走）+ 当前特效 + 选中片段。
/// `label` 记的是「这一步做了什么」，撤销 / 重做时 toast 用它。
#[derive(Clone)]
pub struct VfxUndo {
    pub label: String,
    pub clips: Vec<VfxClip>,
    pub selected: usize,
    pub selected_clip: Option<usize>,
    /// 多选的全部片段（第 31 轮起；主选中 `selected_clip` 必在列表里）
    pub selected_clips: Vec<usize>,
}

fn clips_equal(a: &[VfxClip], b: &[VfxClip]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| {
            x.kind == y.kind
                && x.layer == y.layer
                && x.start == y.start
                && x.dur == y.dur
                && x.offset == y.offset
                && x.fade_in == y.fade_in
                && x.fade_out == y.fade_out
                && x.speed == y.speed
                && x.curve == y.curve
                && x.reverse == y.reverse
                && x.fade_curve == y.fade_curve
                && x.fade_out_curve == y.fade_out_curve
                && x.locked == y.locked
                && x.group == y.group
                && keys_equal(&x.keys, &y.keys)
                && x.tex_override == y.tex_override
                && x.tex_sheet == y.tex_sheet
                && x.params == y.params
        })
}

fn keys_equal(a: &[paint::Keyframe], b: &[paint::Keyframe]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| {
            x.prop == y.prop && (x.t - y.t).abs() < 1e-5 && (x.v - y.v).abs() < 1e-5
        })
}

fn params_to_doc(p: &paint::VfxParams) -> editor_core::project::VfxParamsDoc {
    editor_core::project::VfxParamsDoc {
        color: p.color,
        hue: p.hue,
        sat: p.sat,
        warm: p.warm,
        ox: p.ox,
        oz: p.oz,
        scale: p.scale,
        rot: p.rot,
        blend: p.blend,
        hi: p.hi,
        hi_amt: p.hi_amt,
        shape: p.shape,
        radius: p.radius,
        rate: p.rate,
        lifetime: p.lifetime,
        speed_p: p.speed_p,
        size: p.size,
        count: p.count,
        brightness: p.brightness,
        noise: p.noise,
        turbulence: p.turbulence,
        gravity: p.gravity,
        trail: p.trail,
        floor_fx: p.floor_fx & 3,
        floor_delay: paint::clamp_floor_delay(p.floor_delay),
        floor_radius: paint::clamp_floor_radius(p.floor_radius),
        floor_power: paint::clamp_floor_power(p.floor_power),
        floor_tint: p.floor_tint,
        uv_crop: crate::vfx_render::clamp_uv_crop(p.uv_crop),
        dur: p.dur,
    }
}

fn fin_or(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

fn params_from_doc(
    d: &editor_core::project::VfxParamsDoc,
    base: &paint::VfxParams,
    kind: usize,
) -> paint::VfxParams {
    paint::VfxParams {
        color: d.color,
        hue: fin_or(d.hue, -180.0, 180.0, base.hue),
        sat: fin_or(d.sat, 0.0, 2.0, base.sat),
        warm: fin_or(d.warm, -1.0, 1.0, base.warm),
        ox: fin_or(d.ox, -5.0, 5.0, 0.0),
        oz: fin_or(d.oz, -5.0, 5.0, 0.0),
        scale: fin_or(d.scale, 0.25, 4.0, 1.0),
        rot: crate::vfx_render::clamp_rot(d.rot),
        blend: d.blend & 3,
        hi: d.hi,
        hi_amt: fin_or(d.hi_amt, 0.0, 1.0, 0.0),
        kind,
        layers: base.layers,
        gain_mul: 1.0,
        dur: fin_or(d.dur, 0.25, 60.0, base.dur),
        shape: d.shape % 4,
        radius: fin_or(d.radius, 0.01, 64.0, base.radius),
        rate: fin_or(d.rate, 1.0, 500.0, base.rate),
        lifetime: fin_or(d.lifetime, 0.05, 3.0, base.lifetime),
        speed_p: fin_or(d.speed_p, 0.05, 20.0, base.speed_p),
        size: fin_or(d.size, 0.005, 8.0, base.size),
        count: fin_or(d.count, 1.0, 2000.0, base.count),
        brightness: fin_or(d.brightness, 0.05, 4.0, base.brightness),
        noise: fin_or(d.noise, 0.0, 1.0, base.noise),
        turbulence: fin_or(d.turbulence, 0.0, 2.0, base.turbulence),
        gravity: fin_or(d.gravity, -5.0, 5.0, base.gravity),
        trail: fin_or(d.trail, 0.0, 1.0, base.trail),
        floor_fx: paint::clamp_floor_fx(d.floor_fx),
        floor_delay: paint::clamp_floor_delay(d.floor_delay),
        floor_radius: paint::clamp_floor_radius(d.floor_radius),
        floor_power: paint::clamp_floor_power(d.floor_power),
        // 第 54 轮：老工程没有地面色（[0,0,0]）时，外部特效自动补上贴图主色
        floor_tint: if d.floor_tint == [0, 0, 0] && kind >= KIND_KEYS.len() {
            base.floor_tint
        } else {
            d.floor_tint
        },
        uv_crop: crate::vfx_render::clamp_uv_crop(d.uv_crop),
    }
}

/// 检视器滑块的快照：面板开头拍一张，结尾再拍一张，不同就写回选中组件 / 当前特效的片段。
#[derive(Clone, Copy, PartialEq)]
struct SliderSnap {
    color: [u8; 3],
    hue: f32,
    sat: f32,
    warm: f32,
    ox: f32,
    oz: f32,
    scale: f32,
    rot: f32,
    blend: u8,
    hi: [u8; 3],
    hi_amt: f32,
    shape: usize,
    radius: f32,
    rate: f32,
    lifetime: f32,
    speed_p: f32,
    size: f32,
    count: f32,
    brightness: f32,
    noise: f32,
    turbulence: f32,
    gravity: f32,
    trail: f32,
    floor_fx: u8,
    floor_delay: f32,
    floor_radius: f32,
    floor_power: f32,
}

fn one_f32() -> f32 {
    1.0
}

/// 一套可复用的发射器 / 粒子 / 材质 / 高级参数快照（内置预设与用户预设共用）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VfxPreset {
    pub name: String,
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
    /// 调色（旧预设文件没有这些字段时按原样：色相 0、饱和度 1、冷暖 0、不改主色）。
    #[serde(default)]
    pub hue: f32,
    #[serde(default = "one_f32")]
    pub sat: f32,
    #[serde(default)]
    pub warm: f32,
    #[serde(default)]
    pub color: Option<[u8; 3]>,
}

#[derive(Serialize, Deserialize, Default)]
#[allow(dead_code)]
struct PresetFile {
    #[serde(default)]
    presets: Vec<VfxPreset>,
}

/// 用户预设文件路径（和 `ui.toml` / `project.toml` 同在本地数据目录）。
#[allow(dead_code)]
pub fn user_presets_path() -> PathBuf {
    persist::data_dir().join("vfx_presets.toml")
}

#[allow(dead_code)]
pub fn load_user_presets_from(path: &Path) -> Vec<VfxPreset> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(file) = toml::from_str::<PresetFile>(&text) else {
        return Vec::new();
    };
    let mut out: Vec<VfxPreset> = file
        .presets
        .into_iter()
        .filter(|p| !p.name.trim().is_empty() && p.radius.is_finite() && p.size.is_finite())
        .take(24)
        .collect();
    for p in &mut out {
        p.name = p.name.trim().chars().take(24).collect();
        p.shape %= 4;
        p.hue = if p.hue.is_finite() { p.hue.clamp(-180.0, 180.0) } else { 0.0 };
        p.sat = if p.sat.is_finite() { p.sat.clamp(0.0, 2.0) } else { 1.0 };
        p.warm = if p.warm.is_finite() { p.warm.clamp(-1.0, 1.0) } else { 0.0 };
    }
    out
}

#[allow(dead_code)]
pub fn save_user_presets_to(path: &Path, presets: &[VfxPreset]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir).map_err(|e| format!("建目录失败：{e}"))?;
        }
    }
    let text = toml::to_string_pretty(&PresetFile {
        presets: presets.to_vec(),
    })
    .map_err(|e| format!("序列化失败：{e}"))?;
    fs::write(path, text).map_err(|e| format!("写文件失败：{e}"))
}

/// 三个内置发射器预设（真实可应用，不是占位计数）。
pub fn builtin_presets() -> Vec<VfxPreset> {
    let mk = |name: &str,
              shape: usize,
              radius: f32,
              rate: f32,
              lifetime: f32,
              speed_p: f32,
              size: f32,
              count: f32,
              brightness: f32,
              noise: f32,
              turbulence: f32,
              gravity: f32,
              trail: f32| VfxPreset {
        name: name.to_string(),
        shape,
        radius,
        rate,
        lifetime,
        speed_p,
        size,
        count,
        brightness,
        noise,
        turbulence,
        gravity,
        trail,
        hue: 0.0,
        sat: 1.0,
        warm: 0.0,
        color: None,
    };
    vec![
        mk("火球喷射", 1, 0.20, 90.0, 0.70, 2.80, 0.11, 100.0, 1.50, 0.30, 0.15, -0.30, 0.45),
        mk("魔法圆环", 3, 0.55, 70.0, 1.30, 1.40, 0.10, 90.0, 1.30, 0.25, 0.35, 0.15, 0.25),
        mk("雨雪飘落", 2, 0.80, 100.0, 1.40, 0.35, 0.07, 90.0, 1.00, 0.40, 0.20, -2.20, 0.05),
    ]
}

impl VfxPreset {
    #[allow(dead_code)]
    pub fn from_state(name: &str, v: &VfxState) -> Self {
        Self {
            name: name.to_string(),
            shape: v.shape % 4,
            radius: v.radius,
            rate: v.rate,
            lifetime: v.lifetime,
            speed_p: v.speed_p,
            size: v.size,
            count: v.count,
            brightness: v.brightness,
            noise: v.noise,
            turbulence: v.turbulence,
            gravity: v.gravity,
            trail: v.trail,
            hue: v.hue.clamp(-180.0, 180.0),
            sat: v.sat.clamp(0.0, 2.0),
            warm: v.warm.clamp(-1.0, 1.0),
            color: Some(v.color),
        }
    }
}

/// 每个特效的默认模拟参数（未选中的卡片用它画各自的实时缩略图，选中的卡片跟随右侧滑块）。
fn effect_default_params(e: &Effect) -> paint::VfxParams {
    let kind = e.kind;
    let p = |shape: usize,
             radius: f32,
             rate: f32,
             lifetime: f32,
             speed_p: f32,
             size: f32,
             count: f32,
             brightness: f32,
             noise: f32,
             turbulence: f32,
             gravity: f32,
             trail: f32,
             color: [u8; 3],
             blend: u8| paint::VfxParams {
        color,
        hue: 0.0,
        sat: 1.0,
        warm: 0.0,
        ox: 0.0,
        oz: 0.0,
        scale: 1.0,
        rot: 0.0,
        blend,
        hi: paint::DEFAULT_HI,
        hi_amt: 0.0,
        kind,
        layers: paint::all_layers(kind),
        gain_mul: 1.0,
        dur: e.dur,
        shape,
        radius,
        rate,
        lifetime,
        speed_p,
        size,
        count,
        brightness,
        noise,
        turbulence,
        gravity,
        trail,
        floor_fx: 0,
        floor_delay: 0.0,
        floor_radius: paint::DEFAULT_FLOOR_RADIUS,
        floor_power: 1.0,
        floor_tint: [0, 0, 0],
        uv_crop: crate::vfx_render::UV_CROP_FULL,
    };
    if kind >= KIND_KEYS.len() {
        // 第 73 轮 · 实时着色器（GLSL）：用程序主色，默认加色（黑洞 / 虚空裂隙等需要压暗的用正常混合）
        if e.source == 7 {
            let blend = crate::vfx_lib::lib()
                .effects
                .get(kind.saturating_sub(KIND_KEYS.len()))
                .and_then(|x| x.shader)
                .and_then(crate::shader_fx::def)
                .map(|d| if d.blend_normal { 3 } else { 0 })
                .unwrap_or(0);
            let mut out = p(
                0, 0.50, 60.0, 1.20, 1.00, 0.12, 80.0, 1.40, 0.55, 0.45, 0.0, 0.0, e.color,
                blend,
            );
            out.dur = e.dur;
            out.floor_tint = e.color;
            return out;
        }
        // 外部特效：保留原贴图配色（主色白 = 不染色），默认正常混合，参数保持中性
        let mut out = p(
            0, 0.50, 60.0, 1.20, 1.00, 0.12, 80.0, 1.40, 0.20, 0.15, -0.10, 0.10,
            [255, 255, 255],
            3,
        );
        // 第 53 轮：名字里明确是「地面 / 裂地 / 砸地」的特效，默认自带地面互动（其余关）
        let probe = format!("{} {} {}", e.zh, e.en, e.key).to_lowercase();
        let crack = [
            "地裂", "裂隙", "裂纹", "坑洞", "砸地", "地刺", "crater", "fissure", "ground-crack",
            "crack-warn", "ground-slam", "earth-spike",
        ]
        .iter()
        .any(|k| probe.contains(k));
        let ground = [
            "地面", "祝圣之地", "冰封地面", "ground-flames", "consecrated-ground", "frozen-ground",
            "ground-uppercut", "ground-slide", "magic1_earth", "magic2_earth",
        ]
        .iter()
        .any(|k| probe.contains(k));
        out.floor_fx = if crack {
            3
        } else if ground {
            1
        } else {
            0
        };
        // 第 54 轮：地面动效默认用该特效贴图主色（不再一律中性白）
        out.floor_tint = e.color;
        return out;
    }
    let mut out = match kind {
        6 => p(3, 0.45, 60.0, 1.40, 1.20, 0.10, 80.0, 1.40, 0.25, 0.30, 0.20, 0.30, e.color, 0),
        7 => p(3, 0.45, 70.0, 0.90, 2.80, 0.14, 110.0, 1.40, 0.45, 0.35, -0.15, 0.45, e.color, 0),
        0 => p(1, 0.22, 80.0, 0.75, 2.60, 0.12, 100.0, 1.40, 0.35, 0.18, -0.40, 0.40, e.color, 0),
        1 => p(2, 0.45, 50.0, 0.50, 3.20, 0.08, 40.0, 1.60, 0.55, 0.45, -0.05, 0.35, e.color, 0),
        2 => p(0, 0.25, 90.0, 0.90, 3.40, 0.16, 140.0, 1.50, 0.40, 0.15, -0.60, 0.15, e.color, 0),
        3 => p(0, 0.35, 30.0, 2.20, 0.60, 0.28, 70.0, 0.80, 0.30, 0.12, 0.15, 0.10, e.color, 0),
        4 => p(2, 0.80, 100.0, 1.40, 0.35, 0.07, 90.0, 1.00, 0.40, 0.20, -2.20, 0.05, e.color, 0),
        _ => p(3, 0.55, 70.0, 1.30, 1.40, 0.11, 90.0, 1.40, 0.25, 0.35, 0.15, 0.30, e.color, 0),
    };
    // 落点类特效默认带地面反馈：雷电 / 爆炸 / 暗影冲击 = 光波 + 地裂；魔法阵 / 治疗 = 光波
    out.floor_fx = match kind {
        1 | 2 | 7 => 3,
        5 | 6 => 1,
        _ => 0,
    };
    out
}

#[derive(Clone)]
pub struct Effect {
    /// 规范名（原生特效 = 中文名；外部特效 = 库内原名）。
    pub name: &'static str,
    /// 纯中文显示名。
    pub zh: &'static str,
    /// 纯英文显示名。
    pub en: &'static str,
    pub key: &'static str,
    pub dur: f32,
    pub size_mb: f32,
    /// 卡片描边 / 组件卡强调色（外部特效取贴图主色，仅作展示；默认染色仍是白色不染）。
    pub color: [u8; 3],
    /// `kind`：0..8 = 原生 8 套；>= 8 = 外部特效库下标 + 8。
    pub kind: usize,
    /// 来源：0 原生 · 1 引擎转换 · 2 序列帧 · 3 像素特效。
    pub source: u8,
}

impl Effect {
    /// 按语言取显示名：`en = true` 取英文名，否则取中文名。
    pub fn display_name(&self, en: bool) -> &'static str {
        if en {
            self.en
        } else {
            self.zh
        }
    }

    /// 是否是实时着色器（GLSL）特效。
    pub fn is_shader(&self) -> bool {
        self.source == 7
    }
}

/// 第 48 轮：预览播放时每帧主动预约重绘（放在 update 里调一次）。
///
/// egui 是事件驱动的：没人 `request_repaint()` 就休眠。之前 VFX 工作区里只有「悬停卡片」和
/// 「toast 在场」会请求重绘，播放中的预览反而没人要下一帧——
/// 实测：启动后静置，时间停在 0.42 s 不动、进程 1.5 秒只涨 16 ms CPU；动一下鼠标 / 点一下才走一帧。
/// 这里在播放中每帧预约下一帧，预览才是连续的 60 fps；暂停后自动停手，不空转。
pub fn vfx_repaint_if_playing(ctx: &egui::Context, playing: bool) {
    if playing {
        ctx.request_repaint();
    }
}

pub struct VfxState {
    pub effects: Vec<Effect>,
    /// v0.79.0：外部特效库（`vfx_lib::lib()`，2547+ 套）是否已加载进 `effects`。
    /// 启动 / 恢复工程时只带 8 套原生特效；真正进特效工作区、打开命令面板、选中外部特效时才补全。
    pub lib_loaded: bool,
    /// 特效名显示语言：false = 中文（默认），true = English（设置里切换）。
    pub name_en: bool,
    pub selected: usize,
    /// 左侧分类栏的自定义分类表（落盘在 `vfx_categories.toml`）。
    pub categories: Vec<VfxCategory>,
    /// 左侧分类栏当前选中：0 = 全部，i + 1 = `categories[i]`。
    pub cat_filter: usize,
    /// 正在行内新建 / 重命名的分类（None = 没在编辑）。
    pub cat_edit: Option<CatEdit>,
    pub search: String,
    /// Ctrl+F 请求把焦点放进左栏搜索框（左栏画搜索框时消费掉）。
    pub focus_search: bool,
    pub time: f32,
    pub playing: bool,
    pub speed: f32,
    pub looping: bool,
    pub basic: bool,
    /// 第 58 轮：右栏检视器各区块的展开状态（真折叠，不再用每帧重置的假开关）。
    /// 顺序：0 循环区间 · 1 颜色 · 2 地面动效 · 3 位置与大小 · 4 时长与偏移 ·
    /// 5 淡入淡出 · 6 片段速度 · 7 参数关键帧 · 8 发射器 · 9 粒子 · 10 材质 · 11 噪声与力场。
    /// 第 73 轮：末尾多一项给「着色器」参数卡（只有实时 GLSL 特效才显示）。
    pub sec_open: [bool; 13],
    /// 第 60 轮：左栏排序方式（0 默认顺序 · 1 按名称 · 2 按来源）。
    pub lib_sort: u8,
    pub bottom_tab: usize,
    pub stage: usize,
    /// 第 68 轮：自定义舞台模型（.glb / .obj）路径 + 导入弹窗状态。
    pub stage_model_path: String,
    pub model_dialog_open: bool,
    pub model_dialog_input: String,
    pub model_dialog_error: Option<String>,
    /// 第 78 轮 · 换贴图弹窗：输入 PNG 路径，替换当前片段材质（可还原）。
    pub tex_dialog_open: bool,
    pub tex_dialog_input: String,
    pub tex_dialog_error: Option<String>,
    /// 视口舞台相机（第 50 轮）：中键拖动平移 / Shift+中键环绕 / Ctrl+中键远近 / 中键双击复位；
/// 随 `ui.toml` 落盘（`vfx_cam_*`），重启还原。
    pub cam: crate::vfx_render::VfxCam,
    // 调色：主色 + 色相偏移 + 饱和度 + 冷暖（每个片段各存一份，写回时跟着片段走）
    pub color: [u8; 3],
    pub hue: f32,
    pub sat: f32,
    pub warm: f32,
    // 位置与大小：地面 X / Z 偏移（米）+ 整体缩放（1 = 原大小）+ 水平旋转（度），每个片段各存一份
    pub ox: f32,
    pub oz: f32,
    pub scale: f32,
    pub rot: f32,
    // 材质：混合模式（0 加色 · 1 滤色 · 2 叠加 · 3 正常）+ 高光色 + 高光强度
    pub blend: u8,
    pub hi: [u8; 3],
    pub hi_amt: f32,
    // 「复制多份 / 阵列」卡里的份数（1..=12）
    pub dup_count: f32,
    // 阵列副本之间的时间错开（秒/份；0 = 同一时刻）
    pub dup_stagger: f32,
    // 发射器
    pub shape: usize,
    pub radius: f32,
    pub rate: f32,
    // 粒子
    pub lifetime: f32,
    pub speed_p: f32,
    pub size: f32,
    pub count: f32,
    // 材质
    pub brightness: f32,
    // 高级
    pub noise: f32,
    pub turbulence: f32,
    pub gravity: f32,
    pub trail: f32,
    // 第 53 轮 · 地面互动动效（每个片段各存一份，跟颜色 / 位置一起写回）
    pub floor_fx: u8,
    pub floor_delay: f32,
    pub floor_radius: f32,
    pub floor_power: f32,
    /// 第 54 轮 · 地面动效颜色（[0,0,0] = 自动跟随主色；外部特效为贴图主色，跟片段一起保存）
    pub floor_tint: [u8; 3],
    // ── 合成时间线 ─────────────────────────────────────────────
    /// 时间线上的全部组件片段（「总特效」= 一个特效的全部分层，子组件片段可单独拆出来）。
    pub clips: Vec<VfxClip>,
    /// 当前选中的片段（右侧检视器编辑它；删除 / 分割 / 复制都作用在它身上）。
    pub selected_clip: Option<usize>,
    /// 多选的全部片段（Ctrl+点 / 框选；`selected_clip` 一定也在里面）。空 = 只有单选。
    pub selected_clips: Vec<usize>,
    /// 已经载入滑块的那次选中（用来检测选中变化，只在变化时载入一次）。
    loaded_clip: Option<usize>,
    /// 时间线横向缩放倍率（1 = 适应整条时长，最大 16×）。
    pub tl_zoom: f32,
    /// 时间线可视区起点（秒）。
    pub tl_view: f32,
    /// 正在拖平移条时，指针与滑块左缘的像素差（None = 没在拖平移条）。
    pub tl_pan_grab: Option<f32>,
    /// 时间线框选：按下点与当前点（屏幕坐标；None = 没在框选）。
    pub tl_marquee: Option<(egui::Pos2, egui::Pos2)>,
    /// 本次拖动吸附到的时间点（秒；None = 没吸附），画一条吸附提示线。
    pub tl_snap_at: Option<f32>,
    /// 第 55 轮：刀片模式（开：鼠标点片段任意位置就切开，点哪切哪；B 切换 / Esc 退出）。
    pub blade: bool,
    /// 第 56 轮：主界面「分层」模式（开或按住 Alt 时，视口直接显示每层外框与层名）。
    pub layer_mode: bool,
    /// 第 56 轮：临时隐藏的层（kind, layer）；不落盘，Esc / 显示全部时清掉。
    pub hidden_layers: Vec<(usize, usize)>,
    /// 第 56 轮：单独显示某一层（kind, layer）；None = 按 hidden_layers 正常显示。
    pub isolate_layer: Option<(usize, usize)>,
    /// 第 57 轮：中键旋转视角拖动中（松手时做正 / 顶 / 侧视图吸附）。
    pub cam_orbiting: bool,
    /// 第 57 轮：按住右键滑过层条时，上一帧已经隐藏的层，避免同一层反复提示。
    pub hide_drag_last: Option<usize>,
    /// 第 64 轮：按住空格键时是否已经用来拖拽（拖动播放头 / 平移视野）。用过就不在松手时切换播放。
    pub space_used: bool,
    /// 第 64 轮：视口 Gizmo 当前拖动模式（0 无 · 1 移动 · 2 缩放 · 3 旋转）。
    pub stage_drag: u8,
    /// 缩放 / 旋转开始时的锚点、起始距离与角度（屏幕像素）。
    pub stage_drag_anchor: egui::Pos2,
    pub stage_drag_dist0: f32,
    pub stage_drag_angle0: f32,
    /// 缩放 / 旋转开始时各目标片段的原始 scale / rot：`(片段下标, scale, rot)`。
    pub stage_drag_start: Vec<(usize, f32, f32)>,
    /// 拖动开始时组内每个片段的原始起点 / 时长（多选整体拖动用）。
    drag_group: Vec<(usize, f32, f32)>,
    /// 片段剪贴板（Ctrl+C 复制、Ctrl+V 粘到播放头；每次会话内有效，不落盘）。
    clip_clipboard: Vec<VfxClip>,
    /// 剪贴板里最早那段的起点（粘贴时把它对齐到播放头，其余保持相对时间）。
    clip_clipboard_t0: f32,
    /// 左侧库页签：0 组件库 · 1 总特效（第 70 轮起默认打开整套特效）。
    pub lib_tab: usize,
    /// 第 70 轮：整套特效左栏快捷筛选 0 无 · 1 收藏 · 2 最近打开。
    pub lib_special: u8,
    /// 第 70 轮：收藏的整套特效 key。
    pub fav_keys: std::collections::BTreeSet<String>,
    /// 第 70 轮：最近打开的整套特效 key（最新在前，最多 16 个）。
    pub recent_keys: Vec<String>,
    /// 时间线正在拖的片段。
    pub drag: Option<ClipDrag>,
    /// 是否正在刻度尺上拖动播放头。
    pub scrubbing: bool,
    // ── 撤销 / 重做（只覆盖合成时间线：片段表 + 参数）─────────────
    /// 撤销栈（栈顶 = 最近一步）。
    pub undo_stack: Vec<VfxUndo>,
    /// 重做栈。
    pub redo_stack: Vec<VfxUndo>,
    /// 本次拖动开始前的快照（松手时真有变化才记一步）。
    drag_before: Option<VfxUndo>,
    /// 参数滑块连续拖动时用来合并成一步撤销。
    last_param_undo: Option<std::time::Instant>,
    // ── 第 37 轮：导出（PNG 序列帧 + GIF 动图）────────────────────
    /// 导出面板配置（格式 / 帧率 / 时长 / 输出目录；不写进工程）。
    pub export: crate::vfx_export::VfxExportCfg,
    /// 正在跑的导出任务（None = 没在导出）。
    pub export_job: Option<crate::vfx_export::VfxExportJob>,
    /// 上一帧视口矩形（逻辑点）——截屏裁剪用；由视口绘制每帧写入。
    pub vp_rect: egui::Rect,
    // ── 第 38 轮：淡入淡出曲线 + 自动交叉淡化 ─────────────────────
    /// 「自动交叉淡化」用的过渡时长（秒，默认 0.30；随工程落盘）。
    pub xfade_secs: f32,
    // ── 第 40 轮：播放 / 循环区间 / 打组 / 关键帧 / 导出结果 ──────────
    /// J / K / L 倒放标志（true = 倒着播）。
    pub reverse_play: bool,
    /// 循环区间开关（入点 / 出点有效时按区间循环）。
    pub loop_on: bool,
    pub loop_a: f32,
    pub loop_b: f32,
    /// 下一个打组编号（从 1 起递增）。
    pub next_group_id: u32,
    /// 最近一次导出的产物（导出面板里「打开所在文件夹 / 复制路径」用）。
    pub last_export: Option<crate::vfx_export::ExportDone>,
    /// 视口裁剪框拖动状态：(起始中心 x, 起始中心 y, 按下指针位置)。
    pub crop_drag: Option<(f32, f32, egui::Pos2)>,
    /// 第 40 轮：关键帧卡当前选的属性（0 强度 / 1 大小 / 2 色相 / 3 亮度）与数值框的值。
    pub key_prop: u8,
    pub key_val: f32,
}

impl VfxState {
    /// 全量构造（8 套原生 + 外部特效库）。测试 / 恢复含外部片段的工程用。
    pub fn new() -> Self {
        Self::build(true)
    }

    /// v0.79.0 懒加载构造：只带 8 套原生特效，外部特效库等 `ensure_lib_loaded()` 再补。
    pub fn new_lazy() -> Self {
        Self::build(false)
    }

    /// 补全外部特效库（幂等）。已加载则直接返回。
    pub fn ensure_lib_loaded(&mut self) {
        if self.lib_loaded {
            return;
        }
        self.lib_loaded = true;
        // 外部特效库（引擎转换 + PVFX 序列帧 + 像素特效 + 着色器）按打包顺序追加，kind = 8 + 下标
        for (i, le) in crate::vfx_lib::lib().effects.iter().enumerate() {
            self.effects.push(Effect {
                name: le.name,
                zh: le.zh,
                en: le.en,
                key: le.key,
                dur: le.dur,
                size_mb: le.size_mb,
                color: le.accent,
                kind: i + KIND_KEYS.len(),
                source: le.source,
            });
        }
    }

    /// 不触发加载时的特效总数（懒加载下 = 8 原生 + 库数量提示）。
    pub fn total_effect_count_hint(&self) -> usize {
        if self.lib_loaded {
            self.effects.len()
        } else {
            self.effects.len() + crate::vfx_lib::effect_count_hint()
        }
    }

    fn build(full: bool) -> Self {
        let e = |name, en, key, dur, size_mb, color, kind, source| Effect {
            name,
            zh: name,
            en,
            key,
            dur,
            size_mb,
            color,
            kind,
            source,
        };
        let effects = vec![
            e("火焰", "Flame", KIND_KEYS[0], 1.2, 2.4, [255, 150, 60], 0, 0),
            e("雷电", "Lightning", KIND_KEYS[1], 0.8, 1.9, [255, 228, 150], 1, 0),
            e("爆炸", "Explosion", KIND_KEYS[2], 1.0, 3.1, [255, 190, 90], 2, 0),
            e("烟雾", "Smoke", KIND_KEYS[3], 2.4, 1.2, [178, 166, 152], 3, 0),
            e("雨雪", "Rain and Snow", KIND_KEYS[4], 3.0, 0.8, [234, 236, 224], 4, 0),
            e("魔法阵", "Magic Circle", KIND_KEYS[5], 2.0, 2.2, [238, 128, 176], 5, 0),
            e("治疗光环", "Healing Halo", KIND_KEYS[6], 1.6, 1.4, [110, 240, 180], 6, 0),
            e("暗影冲击", "Shadow Impact", KIND_KEYS[7], 1.0, 2.0, [176, 96, 128], 7, 0),
        ];
        let mut st = Self {
            effects,
            lib_loaded: false,
            name_en: false,
            selected: 0,
            categories: load_categories_from(&user_categories_path()),
            cat_filter: 0,
            cat_edit: None,
            search: String::new(),
            focus_search: false,
            time: 0.0,
            playing: true,
            speed: 1.0,
            looping: true,
            basic: true,
            // 基本页默认只展开最常用的「颜色」「位置与大小」；循环 / 地面 / 时间类先收起。
            // 高级页的四块（发射器 / 粒子 / 材质 / 噪声）默认展开，点进高级就是来看这些的。
            sec_open: [false, true, false, false, false, false, false, false, true, true, true, true, false],
            lib_sort: 0,
            bottom_tab: 0,
            stage: 0,
            stage_model_path: String::new(),
            model_dialog_open: false,
            model_dialog_input: String::new(),
            model_dialog_error: None,
            tex_dialog_open: false,
            tex_dialog_input: String::new(),
            tex_dialog_error: None,
            cam: crate::vfx_render::VfxCam::DEFAULT,
            color: [255, 150, 60],
            hue: 0.0,
            sat: 1.0,
            warm: 0.0,
            ox: 0.0,
            oz: 0.0,
            scale: 1.0,
            rot: 0.0,
            blend: 0,
            hi: paint::DEFAULT_HI,
            hi_amt: 0.0,
            dup_count: 3.0,
            dup_stagger: 0.0,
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
            floor_radius: paint::DEFAULT_FLOOR_RADIUS,
            floor_power: 1.0,
            floor_tint: [0, 0, 0],
            clips: Vec::new(),
            selected_clip: None,
            selected_clips: Vec::new(),
            loaded_clip: None,
            tl_zoom: 1.0,
            tl_view: 0.0,
            tl_pan_grab: None,
            tl_marquee: None,
            tl_snap_at: None,
            blade: false,
            layer_mode: false,
            hidden_layers: Vec::new(),
            isolate_layer: None,
            cam_orbiting: false,
            hide_drag_last: None,
            space_used: false,
            stage_drag: 0,
            stage_drag_anchor: egui::Pos2::ZERO,
            stage_drag_dist0: 1.0,
            stage_drag_angle0: 0.0,
            stage_drag_start: Vec::new(),
            drag_group: Vec::new(),
            clip_clipboard: Vec::new(),
            clip_clipboard_t0: 0.0,
            lib_tab: 1,
            lib_special: 0,
            fav_keys: std::collections::BTreeSet::new(),
            recent_keys: Vec::new(),
            drag: None,
            scrubbing: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            drag_before: None,
            last_param_undo: None,
            export: crate::vfx_export::VfxExportCfg::load(),
            export_job: None,
            vp_rect: egui::Rect::NOTHING,
            xfade_secs: 0.30,
            reverse_play: false,
            loop_on: false,
            loop_a: 0.0,
            loop_b: 0.0,
            next_group_id: 1,
            last_export: None,
            crop_drag: None,
            key_prop: 0,
            key_val: 0.8,
        };
        if full {
            st.ensure_lib_loaded();
        }
        // 首次打开：时间线默认载入火焰的全部组件，预览与改造前保持一致
        st.rebuild_clips();
        st
    }

    // ── 第 37 轮：导出（PNG 序列帧 + GIF 动图）────────────────────

    /// 是否正在导出（导出期间视口隐藏操作提示文字 / 选中框，画面干净）。
    pub fn exporting(&self) -> bool {
        self.export_job.is_some()
    }

    /// 开始导出：按面板里的格式 / 帧率 / 时长建任务，播放头交给轮询从 0 s 起逐帧推进。
    pub fn begin_export(&mut self) -> Result<String, String> {
        if self.export_job.is_some() {
            return Err("已经在导出了，等这一轮跑完（或点取消）".into());
        }
        let cfg = self.export.clone();
        let fps = crate::vfx_export::VfxExportCfg::clamp_fps(cfg.fps);
        let format = cfg.format.min(4);
        let res = cfg.res.min(4);
        // 分辨率预设自带画幅；选了固定分辨率时同步画幅，裁剪框和输出一致
        let aspect = if res != 0 {
            crate::vfx_export::res_aspect(res)
        } else {
            cfg.aspect.min(3)
        };
        let ffmpeg = if crate::vfx_export::is_video_format(format) {
            crate::vfx_export::find_ffmpeg(&cfg.ffmpeg).ok_or_else(|| {
                "未找到 ffmpeg：请把 ffmpeg.exe 放到编辑器同目录 / tools 目录，或加入 PATH，或在导出面板填写路径".to_string()
            })?
        } else {
            std::path::PathBuf::new()
        };
        // 第 40 轮：设了循环区间且开启时，导出默认跟着区间走（起点 = 入点，时长 = 区间长度）
        let (t0, seconds) = match self.loop_range() {
            Some((a, b)) if self.loop_on => (a, crate::vfx_export::VfxExportCfg::clamp_seconds(b - a)),
            _ => (0.0, crate::vfx_export::VfxExportCfg::clamp_seconds(cfg.seconds)),
        };
        self.export.seconds = seconds;
        self.export.aspect = aspect;
        self.export.save();
        let total = ((seconds * fps as f32).round() as usize).clamp(1, 240);
        let stem = export_stem(self.selected);
        let dir = cfg.out_dir();
        let scale = crate::vfx_export::VfxExportCfg::clamp_scale(cfg.scale);
        let bitrate_kbps = crate::vfx_export::VfxExportCfg::clamp_bitrate(cfg.bitrate_kbps);
        self.playing = false;
        self.scrubbing = false;
        self.time = t0;
        self.last_export = None;
        self.export_job = Some(crate::vfx_export::VfxExportJob {
            format,
            fps,
            total,
            done: 0,
            pending: false,
            wait: 0,
            dir,
            base_stem: stem.clone(),
            stem,
            scale,
            aspect,
            crop_cx: crate::vfx_export::VfxExportCfg::clamp_crop(cfg.crop_cx),
            crop_cy: crate::vfx_export::VfxExportCfg::clamp_crop(cfg.crop_cy),
            t0,
            res,
            bitrate_kbps,
            ffmpeg,
            video: None,
            frames_rgb: Vec::new(),
            fw: 0,
            fh: 0,
        });
        let extra = if t0 > 0.0 {
            format!(" · 从循环入点 {:.2} s 起", t0)
        } else {
            String::new()
        };
        Ok(format!("开始导出：共 {} 帧（{:.0} fps）{}", total, fps, extra))
    }

    // ── 第 40 轮：循环播放区间 ───────────────────────────────────
    /// 当前有效循环区间（出点 − 入点 > 0.05 s 才有效）。
    pub fn loop_range(&self) -> Option<(f32, f32)> {
        let dur = self.timeline_duration();
        if !self.loop_a.is_finite() || !self.loop_b.is_finite() {
            return None;
        }
        let a = self.loop_a.clamp(0.0, dur);
        let b = self.loop_b.clamp(0.0, dur);
        if b > a + 0.05 {
            Some((a, b))
        } else {
            None
        }
    }
    fn sync_export_to_loop(&mut self) {
        if let Some((a, b)) = self.loop_range() {
            self.export.seconds = crate::vfx_export::VfxExportCfg::clamp_seconds(b - a);
        }
    }
    /// 把播放头处设为循环入点（快捷键 I）。
    pub fn set_loop_in(&mut self) -> String {
        let dur = self.timeline_duration();
        let a = self.time.clamp(0.0, (dur - 0.05).max(0.0));
        let b = if self.loop_b > a + 0.05 {
            self.loop_b.min(dur)
        } else {
            dur
        };
        self.loop_a = a;
        self.loop_b = b;
        self.loop_on = true;
        self.looping = true;
        self.sync_export_to_loop();
        format!("循环入点：{:.2} s · 区间 {:.2}–{:.2} s", a, a, b)
    }
    /// 把播放头处设为循环出点（快捷键 O）。
    pub fn set_loop_out(&mut self) -> String {
        let dur = self.timeline_duration();
        let mut b = self.time.clamp((0.05_f32).min(dur), dur);
        let mut a = if self.loop_a < b - 0.05 {
            self.loop_a.clamp(0.0, dur)
        } else {
            0.0
        };
        if b <= a + 0.05 {
            b = (a + 0.05).min(dur);
        }
        if b <= a + 0.05 {
            a = 0.0;
        }
        self.loop_a = a;
        self.loop_b = b;
        self.loop_on = true;
        self.looping = true;
        self.sync_export_to_loop();
        format!("循环出点：{:.2} s · 区间 {:.2}–{:.2} s", b, a, b)
    }
    pub fn clear_loop(&mut self) -> String {
        self.loop_a = 0.0;
        self.loop_b = 0.0;
        self.loop_on = false;
        "已清除循环区间".to_string()
    }

    /// 取消正在跑的导出（已写出的 PNG 帧留在磁盘上）。
    pub fn cancel_export(&mut self) -> String {
        match self.export_job.take() {
            Some(mut j) => {
                if crate::vfx_export::is_video_format(j.format) {
                    j.abort_video();
                    format!("已取消导出（已截 {} / {} 帧，视频半成品已删除）", j.done, j.total)
                } else if j.format == 1 || j.format == 2 {
                    format!(
                        "已取消导出（已写出的 {} / {} 帧 PNG 留在 {}）",
                        j.done,
                        j.total,
                        j.png_dir().display()
                    )
                } else {
                    format!("已取消导出（已截 {} / {} 帧，GIF 未写出）", j.done, j.total)
                }
            }
            None => "没有正在进行的导出".into(),
        }
    }

    // ── 自定义分类（左侧分类栏）────────────────────────────────

    /// 空分类（刚建好还没归类、两个清单都空的手动分类）——两个页签都显示，等着归类。
    /// 轨道 / 引擎 / 像素这类自动分类清单本来就是空的，不算空分类。
    fn cat_is_blank(&self, cat: usize) -> bool {
        self.categories.get(cat).map_or(false, |c| {
            auto_cat(&c.name) == AutoCat::None && c.comps.is_empty() && c.effects.is_empty()
        })
    }

    /// 当前页签（0 组件库 / 1 总特效）下左栏显示哪些分类：
    /// 这一页有内容的分类 + 空分类（刚建好还没归类）+ 当前选中的分类。
    pub fn visible_cats(&self, tab: usize) -> Vec<usize> {
        let sel = self.cat_filter.checked_sub(1);
        self.categories
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                Some(*i) == sel
                    || self.cat_is_blank(*i)
                    || if tab == 0 {
                        self.cat_comp_count(*i) > 0
                    } else {
                        self.cat_effect_count(*i) > 0
                    }
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn cat_index_by_name(&self, name: &str) -> Option<usize> {
        self.categories.iter().position(|c| c.name == name)
    }

    /// 分类里实际存在的组件个数：轨道 / 来源类按规则实时统计，自定义分类按清单核对。
    pub fn cat_comp_count(&self, cat: usize) -> usize {
        let Some(c) = self.categories.get(cat) else {
            return 0;
        };
        match auto_cat(&c.name) {
            AutoCat::Track(t) => self
                .effects
                .iter()
                .map(|e| {
                    paint::layers_of(e.kind)
                        .iter()
                        .filter(|d| d.track == t)
                        .count()
                })
                .sum(),
            AutoCat::Engine => self
                .effects
                .iter()
                .filter(|e| e.source == 1)
                .map(|e| paint::layers_of(e.kind).len())
                .sum(),
            AutoCat::Pixel => self
                .effects
                .iter()
                .filter(|e| e.source == 2 || e.source == 3)
                .map(|e| paint::layers_of(e.kind).len())
                .sum(),
            AutoCat::Realistic
            | AutoCat::Anime
            | AutoCat::Stylized
            | AutoCat::Shader
            | AutoCat::Godot
            | AutoCat::Unity
            | AutoCat::Unreal => {
                let src = auto_cat_source(auto_cat(&c.name)).unwrap_or(0);
                self.effects
                    .iter()
                    .filter(|e| e.source == src)
                    .map(|e| paint::layers_of(e.kind).len())
                    .sum()
            }
            AutoCat::None => {
                let mut n = 0;
                for id in &c.comps {
                    let Some((key, name)) = id.split_once("::") else {
                        continue;
                    };
                    let Some(k) = kind_of_key(key) else {
                        continue;
                    };
                    if paint::layers_of(k).iter().any(|d| d.name == name) {
                        n += 1;
                    }
                }
                n
            }
        }
    }

    pub fn cat_effect_count(&self, cat: usize) -> usize {
        let Some(c) = self.categories.get(cat) else {
            return 0;
        };
        match auto_cat(&c.name) {
            AutoCat::Track(_) => 0,
            AutoCat::Engine => self.effects.iter().filter(|e| e.source == 1).count(),
            AutoCat::Pixel => self
                .effects
                .iter()
                .filter(|e| e.source == 2 || e.source == 3)
                .count(),
            AutoCat::Realistic
            | AutoCat::Anime
            | AutoCat::Stylized
            | AutoCat::Shader
            | AutoCat::Godot
            | AutoCat::Unity
            | AutoCat::Unreal => {
                let src = auto_cat_source(auto_cat(&c.name)).unwrap_or(0);
                self.effects.iter().filter(|e| e.source == src).count()
            }
            AutoCat::None => self
                .effects
                .iter()
                .filter(|e| c.effects.iter().any(|k| k == e.key))
                .count(),
        }
    }

    pub fn comp_in_cat(&self, cat: usize, kind: usize, layer: usize) -> bool {
        let Some(c) = self.categories.get(cat) else {
            return false;
        };
        match auto_cat(&c.name) {
            AutoCat::Track(t) => paint::layer_def(kind, layer)
                .map(|d| d.track == t)
                .unwrap_or(false),
            AutoCat::Engine => self.effects.get(kind).map_or(false, |e| e.source == 1),
            AutoCat::Pixel => self
                .effects
                .get(kind)
                .map_or(false, |e| e.source == 2 || e.source == 3),
            AutoCat::Realistic
            | AutoCat::Anime
            | AutoCat::Stylized
            | AutoCat::Shader
            | AutoCat::Godot
            | AutoCat::Unity
            | AutoCat::Unreal => {
                let src = auto_cat_source(auto_cat(&c.name)).unwrap_or(0);
                self.effects.get(kind).map_or(false, |e| e.source == src)
            }
            AutoCat::None => {
                if c.comps.is_empty() {
                    return false;
                }
                let id = comp_id(kind, layer);
                c.comps.iter().any(|x| *x == id)
            }
        }
    }

    pub fn effect_in_cat(&self, cat: usize, kind: usize) -> bool {
        let Some(c) = self.categories.get(cat) else {
            return false;
        };
        let Some(e) = self.effects.get(kind) else {
            return false;
        };
        match auto_cat(&c.name) {
            AutoCat::Track(_) => false,
            AutoCat::Engine => e.source == 1,
            AutoCat::Pixel => e.source == 2 || e.source == 3,
            AutoCat::Realistic => e.source == 4,
            AutoCat::Anime => e.source == 5,
            AutoCat::Stylized => e.source == 6,
            AutoCat::Shader => e.source == 7,
            AutoCat::Godot => e.source == 8,
            AutoCat::Unity => e.source == 9,
            AutoCat::Unreal => e.source == 10,
            AutoCat::None => {
                if c.effects.is_empty() {
                    return false;
                }
                c.effects.iter().any(|k| k == e.key)
            }
        }
    }

    /// 切页签：当前选中的分类在新页签里既没内容、也不是空分类 → 回到「全部」。
    pub fn set_lib_tab(&mut self, tab: usize) {
        self.lib_tab = tab.min(1);
        if self.lib_tab == 0 {
            self.lib_special = 0;
        }
        if let Some(i) = self.cat_filter.checked_sub(1) {
            let has = if self.lib_tab == 0 {
                self.cat_comp_count(i) > 0
            } else {
                self.cat_effect_count(i) > 0
            };
            let empty = self.cat_is_blank(i);
            if !empty && !has {
                self.cat_filter = 0;
            }
        }
    }

    /// 新建分类（只改内存，落盘由界面调 `save_categories`）；新分类立刻选中。
    pub fn add_category(&mut self, raw: &str) -> Result<usize, String> {
        let name = clean_cat_name(raw);
        if name.is_empty() {
            return Err("分类名不能为空".into());
        }
        if self.categories.len() >= MAX_CATEGORIES {
            return Err(format!("分类最多 {MAX_CATEGORIES} 个"));
        }
        if self.categories.iter().any(|c| c.name == name) {
            return Err(format!("已经有「{name}」这个分类了"));
        }
        self.categories.push(VfxCategory {
            name,
            comps: Vec::new(),
            effects: Vec::new(),
        });
        self.cat_filter = self.categories.len();
        Ok(self.categories.len() - 1)
    }

    pub fn rename_category(&mut self, cat: usize, raw: &str) -> Result<String, String> {
        if cat >= self.categories.len() {
            return Err("分类不存在".into());
        }
        let name = clean_cat_name(raw);
        if name.is_empty() {
            return Err("分类名不能为空".into());
        }
        if self
            .categories
            .iter()
            .enumerate()
            .any(|(j, c)| j != cat && c.name == name)
        {
            return Err(format!("已经有「{name}」这个分类了"));
        }
        let old = std::mem::replace(&mut self.categories[cat].name, name.clone());
        if old == name {
            return Ok(format!("分类名还是「{name}」"));
        }
        Ok(format!("已把分类「{old}」改名为「{name}」"))
    }

    /// 删除分类：里面归过的组件 / 特效回到「全部」下；选中与编辑状态跟着修正。
    pub fn delete_category(&mut self, cat: usize) -> Result<String, String> {
        if cat >= self.categories.len() {
            return Err("分类不存在".into());
        }
        let removed = self.categories.remove(cat);
        if self.cat_filter == cat + 1 {
            self.cat_filter = 0;
        } else if self.cat_filter > cat + 1 {
            self.cat_filter -= 1;
        }
        let mut cancel_edit = false;
        if let Some(e) = self.cat_edit.as_mut() {
            if let Some(j) = e.index {
                if j == cat {
                    cancel_edit = true;
                } else if j > cat {
                    e.index = Some(j - 1);
                }
            }
        }
        if cancel_edit {
            self.cat_edit = None;
        }
        Ok(format!("已删除分类「{}」", removed.name))
    }

    /// 组件 (kind, layer) 归入 / 移出分类 `cat`。
    pub fn toggle_comp_cat(&mut self, cat: usize, kind: usize, layer: usize) -> Result<String, String> {
        let id = comp_id(kind, layer);
        let lname = paint::layer_def(kind, layer).map(|d| d.name).unwrap_or("组件");
        let Some(c) = self.categories.get_mut(cat) else {
            return Err("分类不存在".into());
        };
        if auto_cat(&c.name) != AutoCat::None {
            return Err(format!("「{}」按轨道 / 来源自动归类，不用手动调整", c.name));
        }
        if let Some(pos) = c.comps.iter().position(|x| *x == id) {
            c.comps.remove(pos);
            Ok(format!("已把「{lname}」移出「{}」", c.name))
        } else {
            c.comps.push(id);
            Ok(format!("已把「{lname}」归入「{}」", c.name))
        }
    }

    /// 整套特效 `kind` 归入 / 移出分类 `cat`。
    pub fn toggle_effect_cat(&mut self, cat: usize, kind: usize) -> Result<String, String> {
        let Some(e) = self.effects.get(kind) else {
            return Err("特效不存在".into());
        };
        let (key, ename) = (e.key.to_string(), e.display_name(self.name_en));
        let Some(c) = self.categories.get_mut(cat) else {
            return Err("分类不存在".into());
        };
        if auto_cat(&c.name) != AutoCat::None {
            return Err(format!("「{}」按轨道 / 来源自动归类，不用手动调整", c.name));
        }
        if let Some(pos) = c.effects.iter().position(|x| *x == key) {
            c.effects.remove(pos);
            Ok(format!("已把「{ename}」移出「{}」", c.name))
        } else {
            c.effects.push(key);
            Ok(format!("已把「{ename}」归入「{}」", c.name))
        }
    }

    /// 把分类表写回 `vfx_categories.toml`。
    pub fn save_categories(&self) -> Result<(), String> {
        save_categories_to(&user_categories_path(), &self.categories)
    }

    /// 第 60 轮：左栏排序（缩略图网格）。
    /// 0 = 默认顺序（库内原顺序）；1 = 按名称（中文按拼音、English 按字母）；2 = 按来源。
    pub fn apply_lib_sort(&self, indices: &mut Vec<usize>, comps: &mut Vec<(usize, usize)>) {
        let sort = self.lib_sort.min(2);
        if sort == 0 {
            return;
        }
        let en = self.name_en;
        let fx = &self.effects;
        if !indices.is_empty() {
            if sort == 1 {
                indices.sort_by_cached_key(|&i| lib_sort_name_key(fx[i].zh, fx[i].en, en));
            } else {
                indices.sort_by_key(|&i| (fx[i].source, i));
            }
        }
        if !comps.is_empty() {
            if sort == 1 {
                comps.sort_by_cached_key(|&(k, l)| {
                    let d = &paint::layers_of(k)[l];
                    lib_sort_name_key(d.zh, d.en, en)
                });
            } else {
                comps.sort_by_key(|&(k, l)| (fx[k].source, k, l));
            }
        }
    }

    /// 组件卡片右键菜单：添加到播放头 / 开头 + 每个分类的「归入 / 移出」。
    pub fn comp_menu_items(&self, kind: usize, layer: usize) -> Vec<crate::cmd::CtxItem> {
        use crate::cmd::{CtxItem, Exec};
        let mut items = vec![
            CtxItem::new(
                format!("添加到播放头（{:.2} s）", self.time),
                Exec::VfxAddComponent(kind, layer),
            ),
            CtxItem::new("添加到开头（0.00 s）", Exec::VfxAddComponentAt0(kind, layer)),
        ];
        for (ci, c) in self.categories.iter().enumerate() {
            if auto_cat(&c.name) != AutoCat::None {
                continue;
            }
            let inside = self.comp_in_cat(ci, kind, layer);
            items.push(
                CtxItem::new(
                    if inside {
                        format!("移出「{}」", c.name)
                    } else {
                        format!("归入「{}」", c.name)
                    },
                    Exec::VfxCompCatToggle(ci, kind, layer),
                )
                .checked(inside),
            );
        }
        items
    }

    fn snapshot(&self) -> SliderSnap {
        SliderSnap {
            color: self.color,
            hue: self.hue,
            sat: self.sat,
            warm: self.warm,
            ox: self.ox,
            oz: self.oz,
            scale: self.scale,
            rot: self.rot,
            blend: self.blend,
            hi: self.hi,
            hi_amt: self.hi_amt,
            shape: self.shape,
            radius: self.radius,
            rate: self.rate,
            lifetime: self.lifetime,
            speed_p: self.speed_p,
            size: self.size,
            count: self.count,
            brightness: self.brightness,
            noise: self.noise,
            turbulence: self.turbulence,
            gravity: self.gravity,
            trail: self.trail,
            floor_fx: self.floor_fx,
            floor_delay: self.floor_delay,
            floor_radius: self.floor_radius,
            floor_power: self.floor_power,
        }
    }

    /// 第 67 轮 · 内容拆分：把选中组件（没选中 = 当前特效全部组件）的材质裁切到半边。
    /// 反复执行会在当前裁切基础上再切一半（例如 左半 → 左半的左半）；切到不足 3% 时不再继续。
    pub fn crop_selected_content(&mut self, mode: CropMode) -> Result<String, String> {
        let targets: Vec<usize> = {
            let s = self.selected_list();
            if !s.is_empty() {
                s
            } else {
                (0..self.clips.len())
                    .filter(|&i| self.clips[i].kind == self.selected)
                    .collect()
            }
        };
        if targets.is_empty() {
            return Err("时间线为空：先从左栏加一个组件，再拆分内容".into());
        }
        let before = self.undo_snapshot("内容拆分");
        let mut changed = 0usize;
        for &i in &targets {
            if let Some(c) = self.clips.get_mut(i) {
                let next = mode.apply(c.params.uv_crop);
                if next != c.params.uv_crop {
                    c.params.uv_crop = next;
                    changed += 1;
                }
            }
        }
        if changed == 0 {
            return Err("已经切到最小块（不足 3%），不能再切；可点「还原整张」".into());
        }
        self.commit_undo(Some(before));
        let now = self
            .selected_uv_crop()
            .map(Self::crop_label)
            .unwrap_or_else(|| "整张".to_string());
        Ok(format!(
            "内容拆分 · {} → {}（{} 个组件）· 右键可继续拆 / 还原整张",
            mode.label(),
            now,
            changed
        ))
    }

    /// 第 67 轮 · 内容拆分：还原整张材质（取消 uv 裁切）。
    pub fn restore_selected_content(&mut self) -> Result<String, String> {
        let targets: Vec<usize> = {
            let s = self.selected_list();
            if !s.is_empty() {
                s
            } else {
                (0..self.clips.len())
                    .filter(|&i| self.clips[i].kind == self.selected)
                    .collect()
            }
        };
        if targets.is_empty() {
            return Err("时间线为空：没有可还原的组件".into());
        }
        let before = self.undo_snapshot("还原整张材质");
        let mut changed = 0usize;
        for &i in &targets {
            if let Some(c) = self.clips.get_mut(i) {
                if !crate::vfx_render::uv_crop_is_full(c.params.uv_crop) {
                    c.params.uv_crop = crate::vfx_render::UV_CROP_FULL;
                    changed += 1;
                }
            }
        }
        if changed == 0 {
            return Ok("材质已经是整张，无需还原".into());
        }
        self.commit_undo(Some(before));
        Ok(format!("已还原整张材质（{changed} 个组件）"))
    }

    /// 第 78 轮 · 换贴图：这个片段的 kind 是否有可替换的位图材质（着色器是 GLSL 现算，没有贴图）。
    pub fn kind_has_texture(kind: usize) -> bool {
        kind < KIND_KEYS.len()
            || crate::vfx_lib::lib()
                .effects
                .get(kind.saturating_sub(KIND_KEYS.len()))
                .map_or(false, |e| e.shader.is_none())
    }

    /// 第 78 轮 · 换贴图的作用对象：优先选中的片段；没选且当前特效只有一个整套片段 → 该片段；
    /// 已拆成多层又没选中任何层 → None（避免同一张图叠 8 次，提示先选一个组件）。
    pub fn tex_override_target_index(&self) -> Option<usize> {
        if let Some(i) = self.selected_clip {
            if i < self.clips.len() {
                return Some(i);
            }
        }
        let same: Vec<usize> = self
            .clips
            .iter()
            .enumerate()
            .filter(|(_, c)| c.kind == self.selected)
            .map(|(i, _)| i)
            .collect();
        if same.len() == 1 {
            Some(same[0])
        } else {
            None
        }
    }

    /// 当前作用片段的自定义贴图路径（空 = 原贴图）。
    pub fn current_tex_override(&self) -> Option<String> {
        self.tex_override_target_index()
            .and_then(|i| self.clips.get(i))
            .map(|c| c.tex_override.clone())
            .filter(|s| !s.is_empty())
    }

    /// 打开换贴图弹窗：校验目标存在且不是着色器。
    pub fn open_tex_dialog(&mut self) -> Result<(), String> {
        let Some(i) = self.tex_override_target_index() else {
            return Err("先在时间线选中要换贴图的组件（整套已拆层时不能一次全换）".into());
        };
        let kind = self.clips[i].kind;
        if !Self::kind_has_texture(kind) {
            return Err("这套是实时着色器（GLSL）现算的，没有贴图可换".into());
        }
        self.tex_dialog_open = true;
        self.tex_dialog_error = None;
        if self.tex_dialog_input.trim().is_empty() {
            self.tex_dialog_input = self.clips[i].tex_override.clone();
        }
        Ok(())
    }

    /// 第 79 轮：自定义贴图是否动图 GIF（按扩展名判断；实际格式在换贴图时已按文件头校验）。
    pub fn tex_path_is_gif(path: &str) -> bool {
        std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .map_or(false, |e| e.eq_ignore_ascii_case("gif"))
    }

    /// 第 79 轮 · 设置当前片段的序列帧图集（列 × 行、帧率、用前 N 帧）；可撤销、随工程保存。
    pub fn set_tex_sheet_target(&mut self, cols: u32, rows: u32, fps: f32, frames: u32) -> Result<String, String> {
        let Some(i) = self.tex_override_target_index() else {
            return Err("先在时间线选中要设置的组件（整套已拆层时不能一次全设）".into());
        };
        if !Self::kind_has_texture(self.clips[i].kind) {
            return Err("这套是实时着色器（GLSL）现算的，没有贴图可换".into());
        }
        if self.clips[i].tex_override.trim().is_empty() {
            return Err("先换一张自定义贴图，再设置序列帧".into());
        }
        let cfg = TexSheetCfg { cols, rows, fps, frames }.clamped();
        if self.clips[i].tex_sheet.clamped() == cfg {
            return Ok(String::new());
        }
        let before = self.undo_snapshot("序列帧设置");
        if let Some(c) = self.clips.get_mut(i) {
            c.tex_sheet = cfg;
        }
        self.commit_undo(Some(before));
        Ok(if cfg.is_animated() {
            format!(
                "序列帧：{}×{} @ {:.0} fps（{} 帧）· 按时间线循环播放",
                cfg.cols, cfg.rows, cfg.fps, cfg.frame_count()
            )
        } else if cfg.is_sheet() {
            format!("序列帧：{}×{}（帧率 0 = 静态显示第 1 帧）", cfg.cols, cfg.rows)
        } else {
            "整张显示（1×1，未切帧）".to_string()
        })
    }

    /// 第 78 轮 · 换贴图：用 PNG / JPG / WebP / GIF / BMP / TGA 替换当前片段的原材质（可撤销；保存后随工程保留）。
    /// 第 79 轮：支持更多格式 + 动图 GIF + 序列帧图集（tex_sheet 记录列 × 行 / 帧率）。
    pub fn apply_tex_override_to_target(&mut self, raw_path: &str) -> Result<String, String> {
        let Some(i) = self.tex_override_target_index() else {
            return Err("先在时间线选中要换贴图的组件（整套已拆层时不能一次全换）".into());
        };
        let kind = self.clips[i].kind;
        if !Self::kind_has_texture(kind) {
            return Err("这套是实时着色器（GLSL）现算的，没有贴图可换".into());
        }
        let cleaned = raw_path.trim().trim_matches('"').trim();
        if cleaned.is_empty() {
            return Err("请先填写贴图路径".into());
        }
        let path = std::path::PathBuf::from(cleaned);
        if !path.is_file() {
            return Err(format!("找不到图片：{}", path.display()));
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("图片读不出来：{e}"))?;
        let fmt = image::guess_format(&bytes)
            .map_err(|_| "不是可识别的图片文件（支持 PNG / JPG / WebP / GIF / BMP / TGA）".to_string())?;
        let fmt_name = match fmt {
            image::ImageFormat::Png => "PNG",
            image::ImageFormat::Jpeg => "JPG",
            image::ImageFormat::WebP => "WebP",
            image::ImageFormat::Gif => "GIF",
            image::ImageFormat::Bmp => "BMP",
            image::ImageFormat::Tga => "TGA",
            _ => {
                return Err(format!(
                    "不支持的图片格式（{:?}）：只支持 PNG / JPG / WebP / GIF / BMP / TGA",
                    fmt
                ))
            }
        };
        let img = image::load_from_memory_with_format(&bytes, fmt)
            .map_err(|e| format!("{fmt_name} 打不开：{e}"))?;
        let (w, h) = (img.width(), img.height());
        if w == 0 || h == 0 {
            return Err(format!("{fmt_name} 尺寸为 0，无法使用"));
        }
        if w.max(h) > 16384 {
            return Err(format!("{fmt_name} 太大（{w}×{h}），最长边请 ≤ 16384"));
        }
        let path_str = path.display().to_string();
        if self.clips.get(i).map(|c| c.tex_override.as_str()) == Some(path_str.as_str()) {
            return Ok("已在使用这张贴图，无需重复替换".into());
        }
        let is_gif = fmt == image::ImageFormat::Gif;
        let before = self.undo_snapshot("换贴图");
        if let Some(c) = self.clips.get_mut(i) {
            c.tex_override = path_str;
            // 换了一张新图：旧的序列帧切法不再适用，复位为整张静态
            c.tex_sheet = TexSheetCfg::default();
        }
        self.commit_undo(Some(before));
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("贴图");
        let extra = if is_gif {
            " · GIF 动图按帧延时自动循环播放".to_string()
        } else {
            String::new()
        };
        Ok(format!(
            "已换贴图：{name}（{w}×{h}，{fmt_name}{extra}）· 覆盖当前组件原材质 · 可点「还原原贴图」"
        ))
    }

    /// 第 78 轮 · 还原原贴图（撤销可回退）。
    pub fn restore_tex_override(&mut self) -> Result<String, String> {
        let Some(i) = self.tex_override_target_index() else {
            return Err("先在时间线选中要还原贴图的组件".into());
        };
        if self.clips.get(i).map_or(true, |c| c.tex_override.is_empty()) {
            return Ok("当前已经是原贴图".into());
        }
        let before = self.undo_snapshot("还原原贴图");
        if let Some(c) = self.clips.get_mut(i) {
            c.tex_override.clear();
            c.tex_sheet = TexSheetCfg::default();
        }
        self.commit_undo(Some(before));
        Ok("已还原原贴图".into())
    }

    /// 当前选中组件（或当前特效全部组件）是否已经有材质裁切。
    pub fn selected_content_cropped(&self) -> bool {
        let s = self.selected_list();
        let iter: Vec<usize> = if !s.is_empty() {
            s
        } else {
            (0..self.clips.len())
                .filter(|&i| self.clips[i].kind == self.selected)
                .collect()
        };
        iter.into_iter()
            .filter_map(|i| self.clips.get(i))
            .any(|c| !crate::vfx_render::uv_crop_is_full(c.params.uv_crop))
    }

    /// 第 70 轮：当前选中的材质裁切矩形（优先返回第一个已切过的，便于状态可视化）。
    pub fn selected_uv_crop(&self) -> Option<[f32;4]> {
        let s = self.selected_list();
        let iter: Vec<usize> = if !s.is_empty() {
            s
        } else {
            (0..self.clips.len())
                .filter(|&i| self.clips[i].kind == self.selected)
                .collect()
        };
        let all: Vec<[f32;4]> = iter
            .into_iter()
            .filter_map(|i| self.clips.get(i))
            .map(|c| c.params.uv_crop)
            .collect();
        all.iter()
            .copied()
            .find(|uv| !crate::vfx_render::uv_crop_is_full(*uv))
            .or_else(|| all.first().copied())
    }

    /// 第 70 轮：把 uv 裁切矩形说人话（左半 / 右半 / 上半 / 下半 / 左半·上半…）。
    /// 第 76 轮：反复对半切后不再一律叫「左半」，改为精确区间（如 左25–50%），
    /// 避免切成 1/4 后标签还显示「左半」误导用户。
    pub fn crop_label(uv: [f32; 4]) -> String {
        if crate::vfx_render::uv_crop_is_full(uv) {
            return "整张".to_string();
        }
        let axis = |lo: f32, hi: f32, neg: &str, pos: &str| -> Option<String> {
            let size = (hi - lo).max(0.0);
            if size >= 0.985 {
                return None;
            }
            let c = (lo + hi) * 0.5;
            if (size - 0.5).abs() < 0.02 && lo < 0.02 {
                return Some(format!("{neg}半"));
            }
            if (size - 0.5).abs() < 0.02 && hi > 0.98 {
                return Some(format!("{pos}半"));
            }
            let side = if c < 0.5 { neg } else { pos };
            Some(format!(
                "{side}{}–{}%",
                (lo * 100.0).round() as i32,
                (hi * 100.0).round() as i32
            ))
        };
        let mut parts: Vec<String> = Vec::new();
        if let Some(s) = axis(uv[0], uv[2], "左", "右") {
            parts.push(s);
        }
        if let Some(s) = axis(uv[1], uv[3], "上", "下") {
            parts.push(s);
        }
        if parts.is_empty() {
            "整张".to_string()
        } else {
            parts.join("·")
        }
    }

    /// 第 67 轮 · 主界面右键菜单（视口）：内容拆分 + 只留此组件 + 该组件的时间线/属性操作。
    pub fn viewport_menu_items(&self, clip: Option<usize>) -> Vec<crate::cmd::CtxItem> {
        use crate::cmd::{CtxItem, Exec};
        let mut items = Vec::new();
        if self.has_layer_view_filter() {
            items.push(CtxItem::new(
                "显示全部组件（恢复隐藏的层）",
                Exec::VfxShowAllComponents,
            ));
        }
        let cropped = self.selected_content_cropped();
        items.push(CtxItem::new("内容拆分 · 只留左半", Exec::VfxContentCrop(0)));
        items.push(CtxItem::new("内容拆分 · 只留右半", Exec::VfxContentCrop(1)));
        items.push(CtxItem::new("内容拆分 · 只留上半", Exec::VfxContentCrop(2)));
        items.push(CtxItem::new("内容拆分 · 只留下半", Exec::VfxContentCrop(3)));
        items.push(
            CtxItem::new("还原整张材质", Exec::VfxContentRestore)
                .checked(!cropped),
        );
        // 第 78/79 轮 · 换贴图：整套或单个组件换成自定义图片（着色器没有贴图，不显示）
        let tex_available = self
            .tex_override_target_index()
            .and_then(|i| self.clips.get(i))
            .map_or(false, |c| Self::kind_has_texture(c.kind));
        if tex_available {
            let custom = self.current_tex_override().is_some();
            items.push(CtxItem::new(
                if custom {
                    "换贴图（PNG / JPG / GIF / 序列帧）… · 当前为自定义"
                } else {
                    "换贴图（PNG / JPG / GIF / 序列帧）…"
                },
                Exec::VfxTexPick,
            ));
            if custom {
                items.push(CtxItem::new("还原原贴图", Exec::VfxTexRestore));
            }
        }
        if let Some(i) = clip {
            if let Some(c) = self.clips.get(i) {
                if !c.is_whole() {
                    items.push(CtxItem::new(
                        "只保留此组件（隐藏同特效其他层）",
                        Exec::VfxClipOnly(c.kind, c.layer),
                    ));
                }
            }
            items.extend(self.clip_menu_items_at(i, None));
        }
        items
    }

    /// 把滑块值写回：有选中片段 → 只改这个片段；没选中 → 改当前特效的全部片段。
    /// 片段真变了才记撤销步（只是点选组件、把它的参数载入滑块时不记）。
    pub fn write_sliders_to_clips(&mut self) {
        let prev_clips = self.clips.clone();
        let snap = self.snapshot();
        let mk = |base: &paint::VfxParams, kind: usize, s: &SliderSnap| paint::VfxParams {
            color: s.color,
            hue: s.hue,
            sat: s.sat,
            warm: s.warm,
            ox: s.ox.clamp(-5.0, 5.0),
            oz: s.oz.clamp(-5.0, 5.0),
            scale: s.scale.clamp(0.25, 4.0),
            rot: crate::vfx_render::clamp_rot(s.rot),
            blend: s.blend & 3,
            hi: s.hi,
            hi_amt: s.hi_amt.clamp(0.0, 1.0),
            kind,
            layers: base.layers,
            gain_mul: base.gain_mul,
            dur: base.dur,
            shape: s.shape % 4,
            radius: s.radius,
            rate: s.rate,
            lifetime: s.lifetime,
            speed_p: s.speed_p,
            size: s.size,
            count: s.count,
            brightness: s.brightness,
            noise: s.noise,
            turbulence: s.turbulence,
            gravity: s.gravity,
            trail: s.trail,
            floor_fx: paint::clamp_floor_fx(s.floor_fx),
            floor_delay: paint::clamp_floor_delay(s.floor_delay),
            floor_radius: paint::clamp_floor_radius(s.floor_radius),
            floor_power: paint::clamp_floor_power(s.floor_power),
            floor_tint: base.floor_tint,
            uv_crop: base.uv_crop,
        };
        if let Some(i) = self.selected_clip {
            if let Some(c) = self.clips.get_mut(i) {
                c.params = mk(&c.params, c.kind, &snap);
            }
        } else {
            let kind = self.selected;
            for c in &mut self.clips {
                if c.kind == kind {
                    c.params = mk(&c.params, kind, &snap);
                }
            }
        }
        if !clips_equal(&prev_clips, &self.clips) {
            let before = VfxUndo {
                label: "调参数".to_string(),
                clips: prev_clips,
                selected: self.selected,
                selected_clip: self.selected_clip,
                selected_clips: self.selected_clips.clone(),
            };
            self.push_param_undo(before);
        }
    }

    /// 第 33 轮：设置第 `i` 个片段的淡入 / 淡出时长（秒）。夹到 [0, dur] 且两者之和 ≤ dur，
    /// 按 0.01 s 取整；连续调节 700 ms 内合并成一步撤销（同参数滑块）。
    pub fn set_clip_fade(&mut self, i: usize, fade_in: f32, fade_out: f32) -> Result<String, String> {
        let Some(c) = self.clips.get(i) else {
            return Err("选中的片段已经不存在".into());
        };
        if c.locked {
            return Err("片段已锁定：先右键解锁再改淡入淡出".into());
        }
        let dur = c.dur;
        let fi = if fade_in.is_finite() { fade_in.max(0.0) } else { 0.0 };
        let fo = if fade_out.is_finite() { fade_out.max(0.0) } else { 0.0 };
        let (fi, fo) = VfxClip::clamp_fades(fi, fo, dur);
        let fi = (fi * 100.0).round() / 100.0;
        let fo = (fo * 100.0).round() / 100.0;
        let (fi, fo) = VfxClip::clamp_fades(fi, fo, dur);
        if (self.clips[i].fade_in - fi).abs() < 1e-5 && (self.clips[i].fade_out - fo).abs() < 1e-5 {
            return Ok(self.fade_toast(i));
        }
        let prev_clips = self.clips.clone();
        self.clips[i].fade_in = fi;
        self.clips[i].fade_out = fo;
        let before = VfxUndo {
            label: "调淡入淡出".to_string(),
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_param_undo(before);
        Ok(self.fade_toast(i))
    }

    /// 片段淡入淡出的提示文案。
    pub fn fade_toast(&self, i: usize) -> String {
        let Some(c) = self.clips.get(i) else {
            return String::new();
        };
        if c.fade_in <= 1e-4 && c.fade_out <= 1e-4 {
            return format!("「{}」无淡入淡出", c.layer_name(self.name_en));
        }
        format!(
            "「{}」淡入 {:.2} s · 淡出 {:.2} s",
            c.layer_name(self.name_en),
            c.fade_in,
            c.fade_out
        )
    }

    /// 第 33 轮：一键清除选中片段的淡入淡出（一步撤销）。
    pub fn clear_selected_fades(&mut self) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再改淡入淡出"));
        }
        let prev_clips = self.clips.clone();
        let mut n = 0usize;
        for &i in &idxs {
            if let Some(c) = self.clips.get_mut(i) {
                if c.fade_in > 1e-4 || c.fade_out > 1e-4 {
                    n += 1;
                }
                c.fade_in = 0.0;
                c.fade_out = 0.0;
            }
        }
        if n == 0 {
            return Err("选中的片段本来就没有淡入淡出".into());
        }
        let name = self
            .clips
            .get(self.selected_clip.unwrap_or(idxs[0]))
            .map(|c| c.layer_name(self.name_en))
            .unwrap_or("组件");
        let before = VfxUndo {
            label: "清除淡入淡出".to_string(),
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_undo(before);
        if n == 1 {
            Ok(format!("已清除「{}」的淡入淡出", name))
        } else {
            Ok(format!("已清除 {n} 个片段的淡入淡出"))
        }
    }

    /// 第 38 轮：给选中片段设淡入淡出曲线（0 平滑 · 1 线性 · 2 缓起 · 3 缓落）。
    /// 单选 / 多选整组一起改；无变化不记撤销（仍返回提示文案）。
    pub fn set_selected_fade_curve(&mut self, curve: u8) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再改淡入淡出曲线"));
        }
        let cv = VfxClip::clamp_fade_curve(curve);
        let nm = VfxClip::fade_curve_name(cv);
        let single = idxs.len() == 1;
        let msg = if single {
            let name = self
                .clips
                .get(idxs[0])
                .map(|c| c.layer_name(self.name_en))
                .unwrap_or("组件");
            format!(
                "「{}」淡入淡出曲线：{} · {}",
                name,
                nm,
                VfxClip::fade_curve_desc(cv)
            )
        } else {
            format!(
                "已把 {} 个片段淡入淡出曲线设为 {} · {}",
                idxs.len(),
                nm,
                VfxClip::fade_curve_desc(cv)
            )
        };
        let prev_clips = self.clips.clone();
        let mut changed = false;
        for &i in &idxs {
            if let Some(c) = self.clips.get_mut(i) {
                if c.fade_curve != cv {
                    c.fade_curve = cv;
                    changed = true;
                }
            }
        }
        if changed {
            let before = VfxUndo {
                label: if single {
                    "调淡入淡出曲线".to_string()
                } else {
                    "批量调淡入淡出曲线".to_string()
                },
                clips: prev_clips,
                selected: self.selected,
                selected_clip: self.selected_clip,
                selected_clips: self.selected_clips.clone(),
            };
            self.push_param_undo(before);
        }
        Ok(msg)
    }

    /// 第 38 轮：自动交叉淡化 —— 把「后一个片段」整体往前挪，与前一个片段重叠 `seconds` 秒，
    /// 同时前段淡出 = 后段淡入 = 重叠时长（同一条曲线下两段权重互补，交界处不闪黑）。
    /// 单选：当前片段与它后面最近的片段（起点更晚且最小）之间建立；
    /// 多选：按起点排序后，依次对相邻两段建立。整个过程算一步撤销。
    pub fn auto_crossfade_selected(&mut self, seconds: f32) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        let want = if seconds.is_finite() {
            seconds.clamp(0.05, 60.0)
        } else {
            0.30
        };
        // 配对：(前段, 后段)
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        if idxs.len() == 1 {
            let a = idxs[0];
            let a_start = self.clips[a].start;
            let next = self
                .clips
                .iter()
                .enumerate()
                .filter(|(j, c)| *j != a && c.start > a_start + 1e-4)
                .min_by(|(_, x), (_, y)| {
                    x.start
                        .partial_cmp(&y.start)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(j, _)| j)
                .ok_or_else(|| "后面没有起点更晚的片段——先把下一段拖到它后面".to_string())?;
            pairs.push((a, next));
        } else {
            let mut sorted = idxs.clone();
            sorted.sort_by(|&i, &j| {
                self.clips[i]
                    .start
                    .partial_cmp(&self.clips[j].start)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(i.cmp(&j))
            });
            for w in sorted.windows(2) {
                if self.clips[w[1]].start > self.clips[w[0]].start + 1e-4 {
                    pairs.push((w[0], w[1]));
                }
            }
            if pairs.is_empty() {
                return Err("选中的片段起点相同，没有先后关系——先错开起点再自动交叉淡化".into());
            }
        }
        let prev_clips = self.clips.clone();
        let single = idxs.len() == 1;
        let mut done = 0usize;
        let mut first_overlap = 0.0f32;
        let mut first_desc = String::new();
        for (a, b) in pairs {
            let a_end = self.clips[a].end();
            let t = want.min(self.clips[a].dur).min(self.clips[b].dur).max(0.05);
            let new_start = snap_t((a_end - t).max(0.0));
            let hi = t.min(self.clips[a].dur).min(self.clips[b].dur);
            let overlap = (((a_end - new_start).clamp(0.05, hi)) * 100.0).round() / 100.0;
            self.clips[b].start = new_start;
            let (afi, afo) = VfxClip::clamp_fades(self.clips[a].fade_in, overlap, self.clips[a].dur);
            self.clips[a].fade_in = afi;
            self.clips[a].fade_out = afo;
            let (bfi, bfo) = VfxClip::clamp_fades(overlap, self.clips[b].fade_out, self.clips[b].dur);
            self.clips[b].fade_in = bfi;
            self.clips[b].fade_out = bfo;
            if done == 0 {
                first_overlap = overlap;
                first_desc = format!(
                    "「{}」→「{}」：重叠 {:.2} s（后段起点 {:.2} s，前段淡出 / 后段淡入 {:.2} s）",
                    self.clips[a].layer_name(self.name_en),
                    self.clips[b].layer_name(self.name_en),
                    overlap,
                    new_start,
                    overlap
                );
            }
            done += 1;
        }
        if clips_equal(&prev_clips, &self.clips) {
            return Ok(format!(
                "已经是交叉淡化状态（重叠 {:.2} s）",
                first_overlap.max(0.0)
            ));
        }
        let before = VfxUndo {
            label: if single {
                "自动交叉淡化".to_string()
            } else {
                "批量自动交叉淡化".to_string()
            },
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_undo(before);
        if single {
            Ok(format!("已建立交叉淡化 {first_desc}"))
        } else {
            Ok(format!(
                "已在 {done} 处相邻片段之间建立交叉淡化（首处 {}）",
                first_desc
            ))
        }
    }

    /// 第 40 轮：淡出曲线单独设置（None = 跟随淡入曲线；Some(0..3) = 独立曲线）。
    pub fn set_selected_fade_out_curve(&mut self, curve: Option<u8>) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再改曲线"));
        }
        let cv = VfxClip::clamp_out_fade_curve(curve);
        let prev_clips = self.clips.clone();
        let mut changed = false;
        for &i in &idxs {
            if let Some(c) = self.clips.get_mut(i) {
                if c.fade_out_curve != cv {
                    c.fade_out_curve = cv;
                    changed = true;
                }
            }
        }
        let msg = match cv {
            Some(v) => format!("淡出曲线：{} · {}", VfxClip::fade_curve_name(v), VfxClip::fade_curve_desc(v)),
            None => "淡出曲线：跟随淡入".to_string(),
        };
        if changed {
            let before = VfxUndo {
                label: "调淡出曲线".to_string(),
                clips: prev_clips,
                selected: self.selected,
                selected_clip: self.selected_clip,
                selected_clips: self.selected_clips.clone(),
            };
            self.push_param_undo(before);
        }
        Ok(msg)
    }

    /// 第 40 轮：展开式交叉淡化 —— 前后两段各自往交界延伸一半过渡时长（总长不变），
    /// 前段淡出 = 后段淡入 = 过渡时长。配对规则与自动交叉淡化一致（单选配后面最近一段；多选按起点相邻两两配）。
    pub fn expand_crossfade_selected(&mut self, seconds: f32) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        let want = if seconds.is_finite() {
            seconds.clamp(0.05, 60.0)
        } else {
            0.30
        };
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        if idxs.len() == 1 {
            let a = idxs[0];
            let a_start = self.clips[a].start;
            let next = self
                .clips
                .iter()
                .enumerate()
                .filter(|(j, c)| *j != a && c.start > a_start + 1e-4)
                .min_by(|(_, x), (_, y)| {
                    x.start
                        .partial_cmp(&y.start)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(j, _)| j)
                .ok_or_else(|| "后面没有起点更晚的片段——先把下一段拖到它后面".to_string())?;
            pairs.push((a, next));
        } else {
            let mut sorted = idxs.clone();
            sorted.sort_by(|&i, &j| {
                self.clips[i]
                    .start
                    .partial_cmp(&self.clips[j].start)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(i.cmp(&j))
            });
            for w in sorted.windows(2) {
                if self.clips[w[1]].start > self.clips[w[0]].start + 1e-4 {
                    pairs.push((w[0], w[1]));
                }
            }
            if pairs.is_empty() {
                return Err("选中的片段起点相同，没有先后关系——先错开起点再展开式交叉淡化".into());
            }
        }
        let prev_clips = self.clips.clone();
        let single = idxs.len() == 1;
        let mut done = 0usize;
        let mut first_desc = String::new();
        for (a, b) in pairs {
            let a_end = self.clips[a].end();
            let b_start = self.clips[b].start;
            let t = want.min(self.clips[a].dur + 0.5).min(self.clips[b].start + self.clips[b].dur).max(0.05);
            // 两段各往交界延伸：已有重叠记作 ov（负数为空隙），两侧合计延伸 need = t − ov，
            // 前段延长 h1、后段起点提前 h1（后段时长 +h2 保持后段自身长度），重叠正好接近 过渡 秒。
            let ov = a_end - b_start;
            let need = (t - ov).max(0.0);
            let mut h1 = snap_t(((need * 0.5) * 100.0).round() / 100.0);
            h1 = snap_t(h1.min(b_start.max(0.0)));
            let h2 = snap_t((need - h1).max(0.0));
            self.clips[a].dur = snap_t(self.clips[a].dur + h1).max(0.05);
            let a_dur = self.clips[a].dur;
            let (afi, afo) = VfxClip::clamp_fades(self.clips[a].fade_in, t, a_dur);
            self.clips[a].fade_in = afi;
            self.clips[a].fade_out = afo;
            self.clips[b].start = snap_t((b_start - h1).max(0.0));
            self.clips[b].dur = snap_t(self.clips[b].dur + h2).max(0.05);
            let b_dur = self.clips[b].dur;
            let (bfi, bfo) = VfxClip::clamp_fades(t, self.clips[b].fade_out, b_dur);
            self.clips[b].fade_in = bfi;
            self.clips[b].fade_out = bfo;
            if done == 0 {
                first_desc = format!(
                    "「{}」↔「{}」：前段延长 {:.2} s、后段提前 {:.2} s，重叠 {:.2} s（总长不变）",
                    self.clips[a].layer_name(self.name_en),
                    self.clips[b].layer_name(self.name_en),
                    h1,
                    h1,
                    (a_end + h1) - (b_start - h1)
                );
            }
            done += 1;
        }
        if clips_equal(&prev_clips, &self.clips) {
            return Ok("已经是展开式交叉淡化状态".to_string());
        }
        let before = VfxUndo {
            label: if single {
                "展开式交叉淡化".to_string()
            } else {
                "批量展开式交叉淡化".to_string()
            },
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_undo(before);
        if single {
            Ok(format!("已建立展开式交叉淡化 {first_desc}"))
        } else {
            Ok(format!(
                "已在 {done} 处相邻片段之间建立展开式交叉淡化（首处 {}）",
                first_desc
            ))
        }
    }

    // ── 第 40 轮：打组 / 锁定 ────────────────────────────────────
    fn locked_in(&self, idxs: &[usize]) -> usize {
        idxs.iter()
            .filter(|i| self.clips.get(**i).map_or(false, |c| c.locked))
            .count()
    }
    /// 把选中的片段打成一组（拖动其中任意一段，整组一起移）。
    pub fn group_selected(&mut self) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.len() < 2 {
            return Err("先多选至少两个片段（Ctrl+点 / 框选）再打组".into());
        }
        let gid = self.next_group_id.max(1);
        let prev_clips = self.clips.clone();
        for &i in &idxs {
            if let Some(c) = self.clips.get_mut(i) {
                c.group = gid;
            }
        }
        if clips_equal(&prev_clips, &self.clips) {
            return Ok(format!("选中的 {} 个片段已经在同一组", idxs.len()));
        }
        self.next_group_id = gid + 1;
        let before = VfxUndo {
            label: "打组".to_string(),
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_undo(before);
        Ok(format!(
            "已把 {} 个片段打成一组（组 {}）· 拖动其中一段整组一起移，右键可取消打组",
            idxs.len(),
            gid
        ))
    }
    /// 取消选中片段所在的组（整组一起解除）。
    pub fn ungroup_selected(&mut self) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        let mut gids: Vec<u32> = Vec::new();
        for &i in &idxs {
            if let Some(g) = self.clips.get(i).map(|c| c.group) {
                if g != 0 && !gids.contains(&g) {
                    gids.push(g);
                }
            }
        }
        if gids.is_empty() {
            return Err("选中的片段没有打组".into());
        }
        let prev_clips = self.clips.clone();
        let mut n = 0usize;
        for c in self.clips.iter_mut() {
            if c.group != 0 && gids.contains(&c.group) {
                c.group = 0;
                n += 1;
            }
        }
        let before = VfxUndo {
            label: "取消打组".to_string(),
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_undo(before);
        Ok(format!("已取消打组（{} 个片段恢复独立移动）", n))
    }
    /// 锁定 / 解锁选中的片段（锁住后不能拖动 / 裁剪 / 分割 / 删除 / 改关键帧）。
    pub fn set_selected_locked(&mut self, locked: bool) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        let prev_clips = self.clips.clone();
        let mut n = 0usize;
        for &i in &idxs {
            if let Some(c) = self.clips.get_mut(i) {
                if c.locked != locked {
                    c.locked = locked;
                    n += 1;
                }
            }
        }
        if n == 0 {
            return Ok(if locked {
                format!("选中的 {} 个片段本来就已经锁定", idxs.len())
            } else {
                format!("选中的 {} 个片段本来就没有锁定", idxs.len())
            });
        }
        let before = VfxUndo {
            label: if locked { "锁定片段".to_string() } else { "解锁片段".to_string() },
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_undo(before);
        Ok(if locked {
            format!("已锁定 {} 个片段（不能拖动 / 裁剪 / 分割 / 删除；右键可解锁）", n)
        } else {
            format!("已解锁 {} 个片段", n)
        })
    }

    // ── 第 40 轮：参数关键帧（强度 / 大小 / 色相 / 亮度）────────────
    /// 在当前播放头位置给选中片段打一个关键帧（同一属性 0.03 s 内已有则改值）。
    pub fn add_key_for_selected(&mut self, prop: u8, value: f32) -> Result<String, String> {
        let prop = prop.min(KEY_PROP_COUNT as u8 - 1);
        let Some(i) = self.selected_clip else {
            return Err("先在时间线上点选一个组件片段".into());
        };
        let Some(c0) = self.clips.get(i) else {
            return Err("选中的片段已经不存在".into());
        };
        if c0.locked {
            return Err("片段已锁定：先右键解锁再改关键帧".into());
        }
        if !value.is_finite() {
            return Err("关键帧数值要填有效数字".into());
        }
        let (lo, hi) = key_prop_range(prop);
        let v = value.clamp(lo, hi);
        let dur = c0.dur.max(0.05);
        let t = ((self.time - c0.start).clamp(0.0, dur) * 100.0).round() / 100.0;
        let prev_clips = self.clips.clone();
        let c = &mut self.clips[i];
        if let Some(k) = c
            .keys
            .iter_mut()
            .find(|k| k.prop == prop && (k.t - t).abs() < 0.03)
        {
            k.t = t;
            k.v = v;
        } else {
            c.keys.push(paint::Keyframe { prop, t, v });
        }
        c.keys.sort_by(|a, b| {
            a.prop
                .cmp(&b.prop)
                .then(a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal))
        });
        let before = VfxUndo {
            label: "打关键帧".to_string(),
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_param_undo(before);
        let cnt = self.clips[i].key_count(prop);
        let name = self.clips[i].layer_name(self.name_en);
        Ok(format!(
            "「{}」关键帧 · {} @ {:.2} s = {:.2}（共 {} 个）",
            name,
            key_prop_name(prop),
            t,
            v,
            cnt
        ))
    }
    /// 删除选中片段在播放头附近（±0.08 s）某个属性的关键帧。
    pub fn remove_key_near_playhead(&mut self, prop: u8) -> Result<String, String> {
        let prop = prop.min(KEY_PROP_COUNT as u8 - 1);
        let Some(i) = self.selected_clip else {
            return Err("先在时间线上点选一个组件片段".into());
        };
        let Some(c0) = self.clips.get(i) else {
            return Err("选中的片段已经不存在".into());
        };
        if c0.locked {
            return Err("片段已锁定：先右键解锁再改关键帧".into());
        }
        let local = (self.time - c0.start).clamp(0.0, c0.dur);
        let Some((ki, _)) = c0
            .keys
            .iter()
            .enumerate()
            .filter(|(_, k)| k.prop == prop)
            .min_by(|(_, a), (_, b)| {
                (a.t - local)
                    .abs()
                    .partial_cmp(&(b.t - local).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .filter(|(_, k)| (k.t - local).abs() <= 0.08)
        else {
            return Err(format!(
                "播放头 {:.2} s 附近 0.08 s 内没有「{}」关键帧",
                self.time,
                key_prop_name(prop)
            ));
        };
        let prev_clips = self.clips.clone();
        self.clips[i].keys.remove(ki);
        let before = VfxUndo {
            label: "删除关键帧".to_string(),
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_param_undo(before);
        Ok(format!(
            "已删除「{}」的「{}」关键帧（剩 {} 个）",
            self.clips[i].layer_name(self.name_en),
            key_prop_name(prop),
            self.clips[i].key_count(prop)
        ))
    }
    /// 清空选中片段的所有参数关键帧。
    pub fn clear_selected_keys(&mut self) -> Result<String, String> {
        let Some(i) = self.selected_clip else {
            return Err("先在时间线上点选一个组件片段".into());
        };
        let Some(c0) = self.clips.get(i) else {
            return Err("选中的片段已经不存在".into());
        };
        if c0.locked {
            return Err("片段已锁定：先右键解锁再改关键帧".into());
        }
        if c0.keys.is_empty() {
            return Err("选中的片段没有关键帧".into());
        }
        let n = c0.keys.len();
        let prev_clips = self.clips.clone();
        self.clips[i].keys.clear();
        let before = VfxUndo {
            label: "清空关键帧".to_string(),
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_undo(before);
        Ok(format!("已清空「{}」的 {} 个关键帧", self.clips[i].layer_name(self.name_en), n))
    }
    /// 当前选中片段在播放头处某属性的关键帧值（没有关键帧 → None；界面数值框默认值用）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn selected_key_value(&self, prop: u8, local: f32) -> Option<f32> {
        self.selected_clip
            .and_then(|i| self.clips.get(i))
            .and_then(|c| c.key_value(prop, local))
    }

    /// 第 34 轮：设置第 `i` 个片段的播放速度（倍，1.0 = 原速）。夹到 0.10–8.00，按 0.01 取整；
    /// 连续调节 700 ms 内合并成一步撤销（同参数滑块）。时间线位置 / 时长不变。
    pub fn set_clip_speed(&mut self, i: usize, speed: f32) -> Result<String, String> {
        if i >= self.clips.len() {
            return Err("选中的片段已经不存在".into());
        }
        if self.clips[i].locked {
            return Err("片段已锁定：先右键解锁再调速度".into());
        }
        let sp = VfxClip::clamp_speed(speed);
        let sp = ((sp * 100.0).round() / 100.0).clamp(0.1, 8.0);
        if (self.clips[i].speed - sp).abs() < 1e-5 {
            return Ok(self.speed_toast(i));
        }
        let prev_clips = self.clips.clone();
        self.clips[i].speed = sp;
        let before = VfxUndo {
            label: "调片段速度".to_string(),
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_param_undo(before);
        Ok(self.speed_toast(i))
    }

    /// 片段播放速度的提示文案。
    pub fn speed_toast(&self, i: usize) -> String {
        let Some(c) = self.clips.get(i) else {
            return String::new();
        };
        let sp = VfxClip::clamp_speed(c.speed);
        if (sp - 1.0).abs() < 0.005 {
            format!("「{}」片段速度 1.00×（原速）", c.layer_name(self.name_en))
        } else {
            format!("「{}」片段速度 {:.2}× · 时间线时长不变", c.layer_name(self.name_en), sp)
        }
    }

    /// 第 34 轮：把选中片段的速度一键归 1.00×（原速，一步撤销）。
    pub fn reset_selected_speeds(&mut self) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        let prev_clips = self.clips.clone();
        let mut n = 0usize;
        for &i in &idxs {
            if let Some(c) = self.clips.get_mut(i) {
                if (c.speed - 1.0).abs() > 1e-4 {
                    n += 1;
                }
                c.speed = 1.0;
            }
        }
        if n == 0 {
            return Err("选中的片段本来都是原速".into());
        }
        let name = self
            .clips
            .get(self.selected_clip.unwrap_or(idxs[0]))
            .map(|c| c.layer_name(self.name_en))
            .unwrap_or("组件");
        let before = VfxUndo {
            label: "重置片段速度".to_string(),
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_undo(before);
        if n == 1 {
            Ok(format!("已把「{}」速度重置为 1.00×（原速）", name))
        } else {
            Ok(format!("已把 {n} 个片段速度重置为 1.00×（原速）"))
        }
    }

    // ── 第 35 轮：多选批量改属性（时长 / 偏移 / 淡入淡出 / 速度）────────

    /// 给选中片段算一条「已把「X」/ N 个片段 · 项目 设为 值」的提示。
    fn selection_toast(&self, idxs: &[usize], what: &str, val: String) -> String {
        if idxs.len() == 1 {
            let name = self
                .clips
                .get(idxs[0])
                .map(|c| c.layer_name(self.name_en))
                .unwrap_or("组件");
            format!("「{}」{} {}", name, what, val)
        } else {
            format!("已把 {} 个片段{}设为 {}", idxs.len(), what, val)
        }
    }

    /// 第 35 轮：把选中片段的时长一起设为 `dur`（秒，0.05–30、0.05 取整；淡入淡出按各自新时长夹紧）。
    /// 多选整组一起改、一步撤销（700 ms 内连续拖合并）。
    pub fn set_selected_duration(&mut self, dur: f32) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再改时长"));
        }
        if !dur.is_finite() {
            return Err("时长要填有效数字".into());
        }
        let d = snap_t(dur.clamp(0.05, 30.0)).max(0.05);
        let prev_clips = self.clips.clone();
        let mut changed = false;
        for &i in &idxs {
            let Some(c) = self.clips.get_mut(i) else { continue };
            if (c.dur - d).abs() > 1e-5 {
                changed = true;
            }
            c.dur = d;
            let (fi, fo) = VfxClip::clamp_fades(c.fade_in, c.fade_out, c.dur);
            c.fade_in = fi;
            c.fade_out = fo;
        }
        if changed {
            let before = VfxUndo {
                label: if idxs.len() == 1 { "改片段时长".to_string() } else { "批量改片段时长".to_string() },
                clips: prev_clips,
                selected: self.selected,
                selected_clip: self.selected_clip,
                selected_clips: self.selected_clips.clone(),
            };
            self.push_param_undo(before);
        }
        Ok(self.selection_toast(&idxs, "时长", format!("{:.2} s", d)))
    }

    /// 第 35 轮：把选中片段的偏移一起设为 `offset`（秒，0–60、0.05 取整）。
    pub fn set_selected_offset(&mut self, offset: f32) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再改偏移"));
        }
        if !offset.is_finite() {
            return Err("偏移要填有效数字".into());
        }
        let o = snap_t(offset.clamp(0.0, 60.0)).max(0.0);
        let prev_clips = self.clips.clone();
        let mut changed = false;
        for &i in &idxs {
            let Some(c) = self.clips.get_mut(i) else { continue };
            if (c.offset - o).abs() > 1e-5 {
                changed = true;
            }
            c.offset = o;
        }
        if changed {
            let before = VfxUndo {
                label: if idxs.len() == 1 { "改片段偏移".to_string() } else { "批量改片段偏移".to_string() },
                clips: prev_clips,
                selected: self.selected,
                selected_clip: self.selected_clip,
                selected_clips: self.selected_clips.clone(),
            };
            self.push_param_undo(before);
        }
        Ok(self.selection_toast(&idxs, "偏移", format!("{:.2} s", o)))
    }

    /// 第 35 轮：给选中片段设淡入 / 淡出（`None` = 这一侧不动）。单条走 `set_clip_fade`（行为不变）；
    /// 多选时整组一起套用同一时长，各自按自己的片段时长夹紧，一步撤销。
    pub fn set_selected_fades(&mut self, fade_in: Option<f32>, fade_out: Option<f32>) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if idxs.len() == 1 {
            let i = idxs[0];
            let Some(c) = self.clips.get(i) else {
                return Err("选中的片段已经不存在".into());
            };
            if c.locked {
                return Err("片段已锁定：先右键解锁再改淡入淡出".into());
            }
            let fi = fade_in.unwrap_or(c.fade_in);
            let fo = fade_out.unwrap_or(c.fade_out);
            return self.set_clip_fade(i, fi, fo);
        }
        let prev_clips = self.clips.clone();
        let mut changed = false;
        for &i in &idxs {
            let Some(c) = self.clips.get_mut(i) else { continue };
            let fi = fade_in.filter(|v| v.is_finite()).unwrap_or(c.fade_in).max(0.0);
            let fo = fade_out.filter(|v| v.is_finite()).unwrap_or(c.fade_out).max(0.0);
            let (fi, fo) = VfxClip::clamp_fades(fi, fo, c.dur);
            let fi = (fi * 100.0).round() / 100.0;
            let fo = (fo * 100.0).round() / 100.0;
            let (fi, fo) = VfxClip::clamp_fades(fi, fo, c.dur);
            if (c.fade_in - fi).abs() > 1e-5 || (c.fade_out - fo).abs() > 1e-5 {
                changed = true;
            }
            c.fade_in = fi;
            c.fade_out = fo;
        }
        let n = idxs.len();
        let msg = match (fade_in, fade_out) {
            (Some(fi), None) => format!("已把 {n} 个片段淡入设为 {:.2} s", fi.max(0.0)),
            (None, Some(fo)) => format!("已把 {n} 个片段淡出设为 {:.2} s", fo.max(0.0)),
            (Some(fi), Some(fo)) => format!("已把 {n} 个片段淡入淡出设为 {:.2} / {:.2} s", fi.max(0.0), fo.max(0.0)),
            (None, None) => return Ok(String::new()),
        };
        if changed {
            let before = VfxUndo {
                label: "批量调淡入淡出".to_string(),
                clips: prev_clips,
                selected: self.selected,
                selected_clip: self.selected_clip,
                selected_clips: self.selected_clips.clone(),
            };
            self.push_param_undo(before);
        }
        Ok(msg)
    }

    /// 第 35 轮：给选中片段设速度。单条走 `set_clip_speed`；多选整组一起设成同一个倍率，一步撤销。
    pub fn set_selected_speeds(&mut self, speed: f32) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再调速度"));
        }
        if idxs.len() == 1 {
            return self.set_clip_speed(idxs[0], speed);
        }
        let sp = VfxClip::clamp_speed(speed);
        let sp = ((sp * 100.0).round() / 100.0).clamp(0.1, 8.0);
        let prev_clips = self.clips.clone();
        let mut changed = false;
        for &i in &idxs {
            let Some(c) = self.clips.get_mut(i) else { continue };
            if (c.speed - sp).abs() > 1e-5 {
                changed = true;
            }
            c.speed = sp;
        }
        let n = idxs.len();
        let msg = if (sp - 1.0).abs() < 0.005 {
            format!("已把 {n} 个片段速度设为 1.00×（原速）")
        } else {
            format!("已把 {n} 个片段速度设为 {:.2}× · 时间线时长不变", sp)
        };
        if changed {
            let before = VfxUndo {
                label: "批量调片段速度".to_string(),
                clips: prev_clips,
                selected: self.selected,
                selected_clip: self.selected_clip,
                selected_clips: self.selected_clips.clone(),
            };
            self.push_param_undo(before);
        }
        Ok(msg)
    }

    // ── 第 36 轮：速度曲线（渐快 / 渐慢 / 缓入缓出）+ 倒放 ──────────

    /// 给选中片段设速度曲线：0 匀速 · 1 渐快 · 2 渐慢 · 3 缓入缓出。
    /// 单选 / 多选都走这里（多选整组设成同一条曲线）；整段跨过的特效时间仍是 速度 × 时长。
    pub fn set_selected_curve(&mut self, curve: u8) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再改速度曲线"));
        }
        let cv = VfxClip::clamp_curve(curve);
        let nm = VfxClip::curve_name(cv);
        let single = idxs.len() == 1;
        let msg = if single {
            let name = self
                .clips
                .get(idxs[0])
                .map(|c| c.layer_name(self.name_en))
                .unwrap_or("组件");
            if cv == 0 {
                format!("「{}」速度曲线：匀速（全程同一速度）", name)
            } else {
                format!("「{}」速度曲线：{}（{}）", name, nm, VfxClip::curve_desc(cv))
            }
        } else if cv == 0 {
            format!("已把 {} 个片段速度曲线设为 匀速", idxs.len())
        } else {
            format!(
                "已把 {} 个片段速度曲线设为 {}（{}）",
                idxs.len(),
                nm,
                VfxClip::curve_desc(cv)
            )
        };
        let prev_clips = self.clips.clone();
        let mut changed = false;
        for &i in &idxs {
            if let Some(c) = self.clips.get_mut(i) {
                if c.curve != cv {
                    c.curve = cv;
                    changed = true;
                }
            }
        }
        if changed {
            let before = VfxUndo {
                label: if single {
                    "调片段速度曲线".to_string()
                } else {
                    "批量调速度曲线".to_string()
                },
                clips: prev_clips,
                selected: self.selected,
                selected_clip: self.selected_clip,
                selected_clips: self.selected_clips.clone(),
            };
            self.push_param_undo(before);
        }
        Ok(msg)
    }

    /// 给选中片段开 / 关倒放（整组一起）；倒放不改变时间线位置 / 时长，只把片段内部倒着播。
    pub fn set_selected_reverse(&mut self, rev: bool) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再改倒放"));
        }
        let single = idxs.len() == 1;
        let msg = if single {
            let name = self
                .clips
                .get(idxs[0])
                .map(|c| c.layer_name(self.name_en))
                .unwrap_or("组件");
            if rev {
                format!("「{}」已设为倒放（从片段末尾倒着播回开头）", name)
            } else {
                format!("「{}」恢复正向播放", name)
            }
        } else if rev {
            format!("已把 {} 个片段设为倒放", idxs.len())
        } else {
            format!("已把 {} 个片段恢复正向播放", idxs.len())
        };
        let prev_clips = self.clips.clone();
        let mut changed = false;
        for &i in &idxs {
            if let Some(c) = self.clips.get_mut(i) {
                if c.reverse != rev {
                    c.reverse = rev;
                    changed = true;
                }
            }
        }
        if changed {
            let before = VfxUndo {
                label: if single {
                    if rev { "倒放片段" } else { "取消倒放" }.to_string()
                } else {
                    if rev { "批量倒放片段" } else { "批量取消倒放" }.to_string()
                },
                clips: prev_clips,
                selected: self.selected,
                selected_clip: self.selected_clip,
                selected_clips: self.selected_clips.clone(),
            };
            self.push_param_undo(before);
        }
        Ok(msg)
    }

    /// 把选中片段的速度 / 曲线 / 倒放一起归默认（右键「恢复原速与正向」用：速度 1×、匀速、不倒放）。
    pub fn reset_selected_motion(&mut self) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再恢复原速"));
        }
        let prev_clips = self.clips.clone();
        let mut n = 0usize;
        for &i in &idxs {
            if let Some(c) = self.clips.get_mut(i) {
                let dirty = (c.speed - 1.0).abs() > 1e-4 || c.curve != 0 || c.reverse;
                if dirty {
                    n += 1;
                    c.speed = 1.0;
                    c.curve = 0;
                    c.reverse = false;
                }
            }
        }
        if n == 0 {
            return Err("选中的片段本来就是原速、匀速、正向".into());
        }
        let before = VfxUndo {
            label: "重置片段速度与曲线".to_string(),
            clips: prev_clips,
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.push_param_undo(before);
        if n == 1 {
            Ok("已把片段恢复为原速 1.00× · 匀速 · 正向".to_string())
        } else {
            Ok(format!("已把 {n} 个片段恢复为原速 1.00× · 匀速 · 正向"))
        }
    }

    /// 把一个片段的参数载入滑块。
    pub fn load_sliders_from(&mut self, p: &paint::VfxParams) {
        self.color = p.color;
        self.hue = p.hue;
        self.sat = p.sat;
        self.warm = p.warm;
        self.ox = p.ox;
        self.oz = p.oz;
        self.scale = p.scale;
        self.rot = crate::vfx_render::clamp_rot(p.rot);
        self.blend = p.blend & 3;
        self.hi = p.hi;
        self.hi_amt = p.hi_amt;
        self.shape = p.shape % 4;
        self.radius = p.radius;
        self.rate = p.rate;
        self.lifetime = p.lifetime;
        self.speed_p = p.speed_p;
        self.size = p.size;
        self.count = p.count;
        self.brightness = p.brightness;
        self.noise = p.noise;
        self.turbulence = p.turbulence;
        self.gravity = p.gravity;
        self.trail = p.trail;
        self.floor_fx = paint::clamp_floor_fx(p.floor_fx);
        self.floor_delay = paint::clamp_floor_delay(p.floor_delay);
        self.floor_radius = paint::clamp_floor_radius(p.floor_radius);
        self.floor_power = paint::clamp_floor_power(p.floor_power);
        self.floor_tint = if p.floor_tint == [0, 0, 0] && p.kind >= KIND_KEYS.len() {
            self.effects.get(p.kind).map(|e| e.color).unwrap_or([0, 0, 0])
        } else {
            p.floor_tint
        };
    }

    // ── 撤销 / 重做（合成时间线 + 片段参数）──────────────────────

    fn undo_snapshot(&self, label: &str) -> VfxUndo {
        VfxUndo {
            label: label.to_string(),
            clips: self.clips.clone(),
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        }
    }

    /// 把一张「改动前」的快照压进撤销栈并清空重做栈；超过上限丢掉最老的。
    fn push_undo(&mut self, before: VfxUndo) {
        self.undo_stack.push(before);
        if self.undo_stack.len() > VFX_UNDO_MAX {
            let overflow = self.undo_stack.len() - VFX_UNDO_MAX;
            self.undo_stack.drain(0..overflow);
        }
        self.redo_stack.clear();
        self.last_param_undo = None;
    }

    /// 改完再决定要不要压栈：片段真变了才记一步（「打开当前特效」「移到播放头」等可能原地不动）。
    fn commit_undo(&mut self, before: Option<VfxUndo>) {
        let Some(b) = before else { return };
        if !clips_equal(&b.clips, &self.clips) {
            self.push_undo(b);
        }
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }
    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }
    pub fn undo_label(&self) -> Option<&str> {
        self.undo_stack.last().map(|u| u.label.as_str())
    }
    pub fn redo_label(&self) -> Option<&str> {
        self.redo_stack.last().map(|u| u.label.as_str())
    }

    /// 撤销一步；返回给提示条用的中文文案。
    pub fn undo(&mut self) -> String {
        let Some(prev) = self.undo_stack.pop() else {
            return "没有可撤销的操作".into();
        };
        let cur = VfxUndo {
            label: prev.label.clone(),
            clips: std::mem::take(&mut self.clips),
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.redo_stack.push(cur);
        let msg = format!("已撤销：{}", prev.label);
        self.restore_undo(prev);
        msg
    }

    /// 重做一步；返回给提示条用的中文文案。
    pub fn redo(&mut self) -> String {
        let Some(next) = self.redo_stack.pop() else {
            return "没有可重做的操作".into();
        };
        let cur = VfxUndo {
            label: next.label.clone(),
            clips: std::mem::take(&mut self.clips),
            selected: self.selected,
            selected_clip: self.selected_clip,
            selected_clips: self.selected_clips.clone(),
        };
        self.undo_stack.push(cur);
        let msg = format!("已重做：{}", next.label);
        self.restore_undo(next);
        msg
    }

    fn restore_undo(&mut self, st: VfxUndo) {
        self.clips = st.clips;
        self.selected = st.selected.min(self.effects.len().saturating_sub(1));
        self.selected_clip = st.selected_clip.filter(|i| *i < self.clips.len());
        self.selected_clips = st
            .selected_clips
            .into_iter()
            .filter(|i| *i < self.clips.len())
            .collect();
        if self.selected_clip.is_none() {
            self.selected_clips.clear();
        }
        self.loaded_clip = None;
        self.drag = None;
        self.drag_before = None;
        self.drag_group.clear();
        self.tl_marquee = None;
        self.tl_snap_at = None;
        self.scrubbing = false;
        self.last_param_undo = None;
        // 滑块跟着还原后的选中片段（没有就跟着当前特效的第一段）
        let p = self
            .selected_clip
            .and_then(|i| self.clips.get(i))
            .map(|c| c.params)
            .or_else(|| {
                self.clips
                    .iter()
                    .find(|c| c.kind == self.selected)
                    .map(|c| c.params)
            });
        if let Some(p) = p {
            self.load_sliders_from(&p);
        }
    }

    /// 时间线拖动 / 裁剪松手时调用：真改动了片段才记一步。
    pub fn finish_drag(&mut self) {
        let before = self.drag_before.take();
        self.commit_undo(before);
        self.drag = None;
        self.drag_group.clear();
        self.scrubbing = false;
    }

    /// 参数滑块连续拖动合并成一步（700 ms 内的多次写回共用同一张快照）。
    fn push_param_undo(&mut self, before: VfxUndo) {
        let now = std::time::Instant::now();
        let merge = self
            .last_param_undo
            .map_or(false, |t| now.duration_since(t) < std::time::Duration::from_millis(700));
        if !merge {
            self.undo_stack.push(before);
            if self.undo_stack.len() > VFX_UNDO_MAX {
                let overflow = self.undo_stack.len() - VFX_UNDO_MAX;
                self.undo_stack.drain(0..overflow);
            }
            self.redo_stack.clear();
        }
        self.last_param_undo = Some(now);
    }

    // ── 时间线 ⇄ 存档结构（随工程写进 project.toml）───────────────

    /// 导出时间线为存档结构。
    pub fn clip_docs(&self) -> Vec<editor_core::project::VfxClipDoc> {
        self.clips
            .iter()
            .map(|c| editor_core::project::VfxClipDoc {
                kind: key_of_kind(c.kind).to_string(),
                layer: c.layer_raw().to_string(),
                start: c.start,
                dur: c.dur,
                offset: c.offset,
                params: params_to_doc(&c.params),
                fade_in: c.fade_in,
                fade_out: c.fade_out,
                speed: c.speed,
                curve: VfxClip::clamp_curve(c.curve),
                reverse: c.reverse,
                fade_curve: VfxClip::clamp_fade_curve(c.fade_curve),
                fade_out_curve: VfxClip::clamp_out_fade_curve(c.fade_out_curve),
                locked: c.locked,
                group: c.group,
                keys: c
                    .keys
                    .iter()
                    .map(|k| editor_core::project::VfxKeyDoc { prop: k.prop, t: k.t, v: k.v })
                    .collect(),
                tex_override: c.tex_override.clone(),
                tex_sheet: c.tex_sheet.clamped(),
            })
            .collect()
    }

    /// 从存档结构还原时间线：特效 key / 层名对不上的片段丢掉，数值非法回退默认值。
    /// 撤销 / 重做栈一并清空（关档重开从干净状态开始）。
    pub fn clips_from_docs(&mut self, docs: &[editor_core::project::VfxClipDoc]) {
        let mut out = Vec::new();
        for d in docs {
            let Some(kind) = kind_of_key(&d.kind).filter(|k| *k < self.effects.len()) else {
                continue;
            };
            let is_whole = d.layer == WHOLE_LAYER_KEY;
            let layer = if is_whole {
                WHOLE_LAYER
            } else {
                let Some(layer) = paint::layers_of(kind)
                    .iter()
                    .position(|l| l.name == d.layer || l.zh == d.layer || l.en == d.layer)
                else {
                    continue;
                };
                layer
            };
            let base = if kind == self.selected {
                self.preview_params()
            } else {
                effect_default_params(&self.effects[kind])
            };
            let mut p = params_from_doc(&d.params, &base, kind);
            p.kind = kind;
            p.layers = if is_whole {
                paint::all_layers(kind)
            } else {
                1u32 << layer
            };
            p.gain_mul = 1.0;
            let eff_dur = self.effects[kind].dur.max(0.2);
            let dur = if d.dur.is_finite() {
                snap_t(d.dur.clamp(0.05, 60.0)).max(0.05)
            } else {
                eff_dur
            };
            let start = if d.start.is_finite() {
                snap_t(d.start.clamp(0.0, 60.0))
            } else {
                0.0
            };
            let offset = if d.offset.is_finite() {
                snap_t(d.offset.clamp(0.0, 60.0))
            } else {
                0.0
            };
            // 第 33 轮：淡入 / 淡出；老档没有这两个字段 → 0，夹到片段时长内
            let fi = if d.fade_in.is_finite() { d.fade_in.max(0.0) } else { 0.0 };
            let fo = if d.fade_out.is_finite() { d.fade_out.max(0.0) } else { 0.0 };
            let (fade_in, fade_out) = VfxClip::clamp_fades(fi, fo, dur);
            // 第 34 轮：片段速度；老档没有这个字段 → serde 默认 1.0
            let speed = VfxClip::clamp_speed(d.speed);
            // 第 36 轮：速度曲线 / 倒放；老档没有这两个字段 → serde 默认 0 / false
            let curve = VfxClip::clamp_curve(d.curve);
            let reverse = d.reverse;
            // 第 38 轮：淡入淡出曲线；老档没有这个字段 → serde 默认 0（平滑）
            let fade_curve = VfxClip::clamp_fade_curve(d.fade_curve);
            // 第 40 轮：淡出独立曲线 / 锁定 / 打组 / 关键帧
            let fade_out_curve = VfxClip::clamp_out_fade_curve(d.fade_out_curve);
            let locked = d.locked;
            let group = d.group;
            let mut keys: Vec<paint::Keyframe> = d
                .keys
                .iter()
                .filter(|k| k.prop < KEY_PROP_COUNT as u8 && k.t.is_finite() && k.v.is_finite())
                .map(|k| paint::Keyframe {
                    prop: k.prop,
                    t: k.t.clamp(0.0, dur),
                    v: {
                        let (lo, hi) = key_prop_range(k.prop);
                        k.v.clamp(lo, hi)
                    },
                })
                .collect();
            keys.sort_by(|a, b| {
                a.prop
                    .cmp(&b.prop)
                    .then(a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal))
            });
            out.push(VfxClip {
                kind,
                layer,
                start,
                dur,
                offset,
                params: p,
                fade_in,
                fade_out,
                speed,
                curve,
                reverse,
                fade_curve,
                fade_out_curve,
                locked,
                group,
                keys,
                tex_override: d.tex_override.trim().to_string(),
                tex_sheet: d.tex_sheet.clamped(),
            });
        }
        self.clips = out;
        self.next_group_id = self
            .clips
            .iter()
            .map(|c| c.group)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
            .max(1);
        self.selected_clip = None;
        self.selected_clips.clear();
        self.loaded_clip = None;
        self.drag = None;
        self.drag_before = None;
        self.drag_group.clear();
        self.tl_zoom = 1.0;
        self.tl_view = 0.0;
        self.scrubbing = false;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_param_undo = None;
    }

    /// 用当前参数 + 当前特效重建时间线（= 打开「总特效」）。
    /// 第 72 轮：只重建 **1 个整套特效片段**，不再自动拆成逐层片段；用户明确要拆时才拆。
    pub fn rebuild_clips(&mut self) {
        let p = self.preview_params();
        let dur = self.duration();
        self.clips.clear();
        self.selected_clip = None;
        self.selected_clips.clear();
        self.loaded_clip = None;
        self.layer_mode = false;
        self.hidden_layers.clear();
        self.isolate_layer = None;
        self.cam_orbiting = false;
        self.hide_drag_last = None;
        self.clips.push(VfxClip {
            kind: self.selected,
            layer: WHOLE_LAYER,
            start: 0.0,
            dur,
            offset: 0.0,
            params: p,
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
        });
    }

    /// 时间线总时长：特效时长与所有片段末尾的较大值。
    pub fn timeline_duration(&self) -> f32 {
        let end = self
            .clips
            .iter()
            .map(|c| c.end())
            .fold(0.0f32, f32::max);
        end.max(self.duration()).clamp(0.5, 60.0)
    }

    // ── 多选 / 时间线缩放平移（第 31 轮）──────────────────────────

    /// 当前多选的全部片段下标（升序；主选中 `selected_clip` 一定在列表里）。没选中 → 空。
    pub fn selected_list(&self) -> Vec<usize> {
        let Some(i) = self.selected_clip else {
            return Vec::new();
        };
        if i >= self.clips.len() {
            return Vec::new();
        }
        if !self.selected_clips.contains(&i) {
            // 主选中被外部直接改过（没走选中方法）：以主选中为准
            return vec![i];
        }
        let mut v: Vec<usize> = self
            .selected_clips
            .iter()
            .copied()
            .filter(|&k| k < self.clips.len() && k != i)
            .collect();
        v.push(i);
        v.sort_unstable();
        v
    }

    /// 只选中一个片段。
    pub fn select_only(&mut self, i: usize) {
        if i < self.clips.len() {
            self.selected_clip = Some(i);
            self.selected_clips = vec![i];
        }
    }

    /// 取消全部选中。
    pub fn clear_selection(&mut self) {
        self.selected_clip = None;
        self.selected_clips.clear();
    }

    /// Ctrl+点：有就取消、没有就加进多选；新加的成为主选中。
    pub fn toggle_select(&mut self, i: usize) {
        if i >= self.clips.len() {
            return;
        }
        let mut cur = self.selected_list();
        if let Some(pos) = cur.iter().position(|&k| k == i) {
            cur.remove(pos);
            self.selected_clips = cur.clone();
            self.selected_clip = cur.last().copied();
        } else {
            cur.push(i);
            cur.sort_unstable();
            self.selected_clips = cur;
            self.selected_clip = Some(i);
        }
    }

    /// 把一批片段设为多选（框选 / 全选用）；`primary` 不存在时取最后一个。
    pub fn select_many(&mut self, idxs: Vec<usize>, primary: Option<usize>) {
        let mut v: Vec<usize> = idxs.into_iter().filter(|&k| k < self.clips.len()).collect();
        v.sort_unstable();
        v.dedup();
        if v.is_empty() {
            self.clear_selection();
            return;
        }
        let prim = primary.filter(|p| v.contains(p)).unwrap_or(*v.last().unwrap());
        self.selected_clip = Some(prim);
        self.selected_clips = v;
    }

    /// 全选时间线上的片段。
    pub fn select_all(&mut self) -> usize {
        let n = self.clips.len();
        self.selected_clips = (0..n).collect();
        self.selected_clip = if n > 0 { Some(n - 1) } else { None };
        n
    }

    /// 片段增删后把多选下标映射到新位置（`map[旧下标] = 新下标`）。
    fn remap_selection(&mut self, map: &[Option<usize>]) {
        let mut out = Vec::new();
        for &i in &self.selected_clips {
            if let Some(Some(k)) = map.get(i) {
                if !out.contains(k) {
                    out.push(*k);
                }
            }
        }
        let prim = self.selected_clip.and_then(|i| map.get(i).copied().flatten());
        self.selected_clip = prim;
        if prim.is_none() {
            out.clear();
        } else if let Some(p) = prim {
            if !out.contains(&p) {
                out.push(p);
                out.sort_unstable();
            }
        }
        self.selected_clips = out;
    }

    /// 时间线可视时长（秒）：总时长 ÷ 缩放倍率。
    pub fn tl_view_span(&self) -> f32 {
        let dur = self.timeline_duration().max(0.01);
        dur / self.tl_zoom.clamp(1.0, 16.0)
    }

    /// 把缩放 / 平移夹回合法范围（总时长变了之后也要调用）。
    pub fn clamp_tl_view(&mut self) {
        let dur = self.timeline_duration().max(0.01);
        self.tl_zoom = if self.tl_zoom.is_finite() { self.tl_zoom.clamp(1.0, 16.0) } else { 1.0 };
        let span = dur / self.tl_zoom;
        self.tl_view = if self.tl_view.is_finite() {
            self.tl_view.clamp(0.0, (dur - span).max(0.0))
        } else {
            0.0
        };
    }

    /// 以画面宽度比例 `anchor`（0 左 .. 1 右，默认 0.5 = 播放头位置）为锚点缩放到 `zoom` 倍。
    pub fn tl_zoom_to(&mut self, zoom: f32, anchor: f32) {
        let dur = self.timeline_duration().max(0.01);
        let old_span = self.tl_view_span();
        let a = anchor.clamp(0.0, 1.0);
        let t_at = self.tl_view + a * old_span;
        self.tl_zoom = if zoom.is_finite() { zoom.clamp(1.0, 16.0) } else { 1.0 };
        let new_span = dur / self.tl_zoom;
        self.tl_view = t_at - a * new_span;
        self.clamp_tl_view();
    }

    /// 缩放倍率 ×`k`（工具栏 −/＋ 与 Ctrl+滚轮用），锚点默认取播放头在画面里的比例。
    pub fn tl_zoom_by(&mut self, k: f32, anchor: Option<f32>) {
        let dur = self.timeline_duration().max(0.01);
        let span = self.tl_view_span();
        let a = anchor.unwrap_or_else(|| ((self.time - self.tl_view) / span).clamp(0.0, 1.0));
        let z = self.tl_zoom * k;
        self.tl_zoom_to(z, a);
        let _ = dur;
    }

    /// 适应整条时长（1×，回到开头）。
    pub fn tl_zoom_fit(&mut self) {
        self.tl_zoom = 1.0;
        self.tl_view = 0.0;
    }

    /// 在 `at` 秒处加入一个组件片段（来自 `kind` 的第 `layer` 层）。
    pub fn add_component(&mut self, kind: usize, layer: usize, at: f32) -> usize {
        let kind = kind.min(self.effects.len().saturating_sub(1));
        if layer >= paint::layers_of(kind).len() {
            return usize::MAX;
        }
        let mut params = if kind == self.selected {
            self.preview_params()
        } else {
            effect_default_params(&self.effects[kind])
        };
        params.layers = 1u32 << layer;
        params.gain_mul = 1.0;
        let dur = self.effects[kind].dur.max(0.2);
        let start = snap_t(at.max(0.0));
        let lname = paint::layer_def(kind, layer).map(|d| d.name).unwrap_or("组件");
        let before = self.undo_snapshot(&format!("添加组件「{}」", lname));
        self.clips.push(VfxClip {
            kind,
            layer,
            start,
            dur,
            offset: 0.0,
            params,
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
        });
        self.selected_clip = Some(self.clips.len() - 1);
        self.selected_clips = vec![self.clips.len() - 1];
        self.push_undo(before);
        self.clips.len() - 1
    }

    /// 第 72 轮：显式拆分。把第 i 个「整套特效」片段拆成该特效每个真实图层各 1 个独立片段。
    /// 只有用户点「拆分为 N 个独立图层」或右键组件库选具体一层时才调用；打开整套特效不会调用它。
    pub fn explode_whole_clip_at(&mut self, i: usize, record_undo: bool) -> Result<usize, String> {
        let Some(c) = self.clips.get(i).cloned() else {
            return Err("找不到要拆分的片段".into());
        };
        if !c.is_whole() {
            return Err("这个片段已经是独立图层，不需要再拆分".into());
        }
        let n = paint::layers_of(c.kind).len();
        if n == 0 {
            return Err("这套特效没有可拆分的图层".into());
        }
        let before = record_undo
            .then(|| self.undo_snapshot(&format!("拆分整套特效为 {} 个独立图层", n)));
        let built: Vec<VfxClip> = (0..n)
            .map(|l| {
                let mut cp = c.clone();
                cp.layer = l;
                cp.params = c.params.clone();
                cp.params.layers = 1u32 << l;
                // 整套换过贴图时拆层不复制同一张图（否则 8 层叠 8 次）；拆完按原组件显示，可单独再换
                if c.is_whole() {
                    cp.tex_override.clear();
                }
                cp
            })
            .collect();
        self.clips.splice(i..i + 1, built);
        self.clear_selection();
        self.loaded_clip = None;
        self.isolate_layer = None;
        self.hidden_layers.retain(|(k, l)| *k != c.kind || *l != WHOLE_LAYER);
        if let Some(b) = before {
            self.push_undo(b);
        }
        Ok(n)
    }

    /// 测试辅助：把时间线上所有整套特效片段显式拆成逐层片段（旧测试是按逐层片段写的）。
    #[cfg(test)]
    pub fn split_all_layers_for_test(&mut self) {
        let idxs: Vec<usize> = self
            .clips
            .iter()
            .enumerate()
            .filter(|(_, c)| c.is_whole())
            .map(|(i, _)| i)
            .collect();
        for i in idxs.into_iter().rev() {
            let _ = self.explode_whole_clip_at(i, false);
        }
    }

    /// 工具栏 / 右键菜单「拆分为 N 个独立图层」的入口：只作用于当前选中的整套特效片段。
    pub fn explode_selected_whole(&mut self) -> Result<String, String> {
        let Some(i) = self.selected_clip else {
            return Err("先在时间线上选中整套特效片段".into());
        };
        if !self.clips.get(i).map(|c| c.is_whole()).unwrap_or(false) {
            return Err("选中片段已是独立图层，无需再拆分；整套特效才能拆分".into());
        }
        let n = self.explode_whole_clip_at(i, true)?;
        Ok(format!("已拆分为 {n} 个独立图层 · 可在时间线逐个调整"))
    }

    /// 选中某特效的某层：若当前该特效还是「整套特效」片段，先显式拆成 N 个独立图层再选中该层；
    /// 时间线上有它的片段就选一个（播放头不在片段内时移到片段中间，按 S 就能切），没有就补一个到播放头。
    pub fn select_layer(&mut self, kind: usize, layer: usize) -> Option<String> {
        let mut explode_note = String::new();
        let whole_idx = self
            .clips
            .iter()
            .enumerate()
            .filter(|(_, c)| c.kind == kind && c.is_whole())
            .map(|(i, _)| i)
            .find(|&i| {
                let c = &self.clips[i];
                self.time > c.start + 0.05 && self.time < c.end() - 0.05
            })
            .or_else(|| {
                self.clips
                    .iter()
                    .position(|c| c.kind == kind && c.is_whole())
            });
        if let Some(wi) = whole_idx {
            if let Ok(n) = self.explode_whole_clip_at(wi, true) {
                explode_note = format!("已拆分为 {n} 个独立图层 · ");
            }
        }
        let idxs: Vec<usize> = self
            .clips
            .iter()
            .enumerate()
            .filter(|(_, c)| c.kind == kind && c.layer == layer)
            .map(|(i, _)| i)
            .collect();
        if !idxs.is_empty() {
            let t = self.time;
            // 优先选播放头已经落在里面的那一段；否则选第一段
            let i = idxs
                .iter()
                .copied()
                .find(|&i| {
                    let c = &self.clips[i];
                    t > c.start + 0.05 && t < c.end() - 0.05
                })
                .unwrap_or(idxs[0]);
            self.selected_clip = Some(i);
            self.selected_clips = vec![i];
            let name = self.clips[i].layer_name(self.name_en);
            let (s, e) = (self.clips[i].start, self.clips[i].end());
            if t <= s + 0.05 || t >= e - 0.05 {
                self.time = snap_t((s + e) * 0.5);
                return Some(format!(
                    "{explode_note}已选中组件：{name} · 播放头移到 {:.2} s，按 S 即可切开",
                    self.time
                ));
            }
            return Some(format!("{explode_note}已选中组件：{name}"));
        }
        let i = self.add_component(kind, layer, self.time);
        if let Some(c) = self.clips.get(i).cloned() {
            // 新加到播放头的片段起点 = 播放头，直接把播放头挪到中间：选中后按 S 立刻能切
            self.time = snap_t(c.start + c.dur * 0.5);
            return Some(format!(
                "{explode_note}已把组件加到 {:.2} s · 播放头移到 {:.2} s，按 S 即可切开",
                c.start, self.time
            ));
        }
        None
    }

    /// 删除时间线上某特效某层的全部片段，返回删除个数。
    pub fn delete_layer(&mut self, kind: usize, layer: usize) -> usize {
        let lname = self
            .clips
            .iter()
            .find(|c| c.kind == kind && c.layer == layer)
            .map(|c| c.layer_name(self.name_en))
            .unwrap_or("组件");
        let before = self.undo_snapshot(&format!("删除整层「{}」", lname));
        let mut kept = Vec::with_capacity(self.clips.len());
        let mut map: Vec<Option<usize>> = vec![None; self.clips.len()];
        for (i, c) in self.clips.iter().enumerate() {
            if c.kind == kind && c.layer == layer {
                continue;
            }
            map[i] = Some(kept.len());
            kept.push(c.clone());
        }
        let removed = self.clips.len() - kept.len();
        self.clips = kept;
        self.remap_selection(&map);
        if self.selected_clip.is_none() {
            self.loaded_clip = None;
        }
        if removed > 0 {
            self.push_undo(before);
        }
        removed
    }

    /// 删除选中的片段（多选时一次全删，算一步撤销）。
    pub fn delete_selected(&mut self) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再删"));
        }
        let name = self.clips[idxs[0]].layer_name(self.name_en);
        let label = if idxs.len() == 1 {
            format!("删除组件「{}」", name)
        } else {
            format!("删除 {} 个片段", idxs.len())
        };
        let before = self.undo_snapshot(&label);
        let mut kept = Vec::with_capacity(self.clips.len().saturating_sub(idxs.len()));
        for (i, c) in self.clips.iter().enumerate() {
            if !idxs.contains(&i) {
                kept.push(c.clone());
            }
        }
        self.clips = kept;
        self.clear_selection();
        self.loaded_clip = None;
        self.push_undo(before);
        if idxs.len() == 1 {
            Ok(format!("已删除组件：{}", name))
        } else {
            Ok(format!("已删除 {} 个片段（Ctrl+Z 可一起撤销）", idxs.len()))
        }
    }

    /// 把第 `i` 段在 `t` 秒处切成左右两段（右侧片段带时间偏移，画面连续）；不动选中 / 撤销。
    /// 返回 `(右段下标, 实际切口秒数, 组件名)`。
    fn split_clip_no_undo(&mut self, i: usize, t: f32) -> Result<(usize, f32, String), String> {
        let Some(c) = self.clips.get(i).cloned() else {
            return Err("要拆的片段已经不存在".into());
        };
        if c.locked {
            return Err("片段已锁定：先右键解锁再分割".into());
        }
        if t <= c.start + 0.05 || t >= c.end() - 0.05 {
            return Err(format!(
                "切口要在片段中间（{:.2}–{:.2} s，离两端至少 0.05 s）",
                c.start + 0.05,
                c.end() - 0.05
            ));
        }
        let left_dur = snap_t(t - c.start).max(0.05);
        let cut = c.start + left_dur;
        let right_dur = (c.end() - cut).max(0.05);
        let mut left = c.clone();
        left.dur = left_dur;
        // 第 33 轮：左段保留淡入（夹进新时长），右段的淡出归右段
        let (lfi, _) = VfxClip::clamp_fades(c.fade_in, 0.0, left.dur);
        left.fade_in = lfi;
        left.fade_out = 0.0;
        // 第 40 轮：关键帧按切口拆开 —— 左段留切口前的，右段时间戳往前挪 left_dur
        left.keys.retain(|k| k.t <= left_dur + 1e-4);
        let mut right = c.clone();
        right.keys = c
            .keys
            .iter()
            .filter(|k| k.t >= left_dur - 1e-4)
            .map(|k| paint::Keyframe {
                prop: k.prop,
                t: (k.t - left_dur).max(0.0),
                v: k.v,
            })
            .collect();
        right.start = cut;
        right.dur = right_dur;
        // 第 34 轮：切口处特效自身时间要接得上 → 右段偏移 = 左段末尾对应的特效时间。
        // 第 36 轮：带速度曲线时按 F(u) 算；倒放片段右段从切口时间倒着走，偏移 = 切口时间 − 右段跨过的特效时间。
        let sp0 = VfxClip::clamp_speed(c.speed);
        right.offset = if c.reverse {
            (c.effect_time_at(left_dur) - sp0 * right.dur).max(0.0)
        } else {
            c.effect_time_at(left_dur).max(0.0)
        };
        let (_, rfo) = VfxClip::clamp_fades(0.0, c.fade_out, right.dur);
        right.fade_in = 0.0;
        right.fade_out = rfo;
        let name = c.layer_name(self.name_en).to_string();
        self.clips[i] = left;
        self.clips.push(right);
        Ok((self.clips.len() - 1, cut, name))
    }

    /// 在任意时间 `t` 把时间线第 `i` 段切成两段（右键「在此处切开」/ Alt+点片段 / 刀片模式）。
    /// 右段成为选中片段，播放头移到切口，记一步撤销。
    pub fn split_clip_at(&mut self, i: usize, t: f32) -> Result<String, String> {
        let name0 = self
            .clips
            .get(i)
            .map(|c| c.layer_name(self.name_en))
            .unwrap_or_else(|| "组件".into());
        let before = self.undo_snapshot(&format!("分割组件「{}」", name0));
        let (ri, cut, name) = self.split_clip_no_undo(i, t)?;
        self.selected_clip = Some(ri);
        self.selected_clips = vec![ri];
        self.time = snap_t(cut);
        self.push_undo(before);
        Ok(format!("已在 {:.2} s 分割「{}」", cut, name))
    }

    /// 在播放头处把选中片段切成左右两段（右侧片段带时间偏移，画面连续）。
    pub fn split_selected(&mut self) -> Result<String, String> {
        let Some(i) = self.selected_clip else {
            return Err("先在时间线点选一个片段（或直接双击片段任意位置切开 / 按 B 刀片模式点哪切哪）".into());
        };
        let Some(c) = self.clips.get(i).cloned() else {
            self.selected_clip = None;
            return Err("选中的片段已经不存在".into());
        };
        if c.locked {
            return Err("片段已锁定：先右键解锁再分割".into());
        }
        let t = self.time;
        if t <= c.start + 0.05 || t >= c.end() - 0.05 {
            return Err(format!(
                "播放头不在所选片段内：直接双击片段上要切的位置（最快）；或点片段挪播放头再按 S；Alt+点 / 按 B 刀片模式也行 · 片段范围 {:.2}–{:.2} s",
                c.start, c.end()
            ));
        }
        self.split_clip_at(i, t)
    }

    /// 没选片段时按 S：播放头下恰好只有 1 段就直接切它；多段重叠则提示选哪段 / 一刀全切。
    pub fn split_smart(&mut self) -> Result<String, String> {
        if self.selected_clip.is_some() {
            return self.split_selected();
        }
        let t = self.time;
        let hits: Vec<usize> = self
            .clips
            .iter()
            .enumerate()
            .filter(|(_, c)| t > c.start + 0.05 && t < c.end() - 0.05)
            .map(|(i, _)| i)
            .collect();
        match hits.len() {
            0 => Err("播放头不在片段中间：直接双击片段上要切的位置就能切开；或点片段挪播放头再按 S / 按 B 刀片模式".into()),
            1 => {
                let i = hits[0];
                self.selected_clip = Some(i);
                self.selected_clips = vec![i];
                self.split_selected()
            }
            n => Err(format!(
                "播放头下有 {n} 个组件叠在一起：先点选要切的那一个（或按 B 刀片模式 / Alt+点），按 Shift+S 可一刀全切"
            )),
        }
    }

    /// Shift+S：一刀切开播放头下的全部未锁定组件（一步撤销，切完各段互相独立）。
    pub fn split_all_at_playhead(&mut self) -> Result<String, String> {
        let t = self.time;
        let targets: Vec<usize> = self
            .clips
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.locked && t > c.start + 0.05 && t < c.end() - 0.05)
            .map(|(i, _)| i)
            .collect();
        if targets.is_empty() {
            let locked = self
                .clips
                .iter()
                .filter(|c| c.locked && t > c.start + 0.05 && t < c.end() - 0.05)
                .count();
            return Err(if locked > 0 {
                format!("播放头下有 {locked} 段已锁定：先右键解锁，再按 Shift+S 一刀全切")
            } else {
                "播放头不在任何片段中间：把播放头放到要切的位置再按 Shift+S".into()
            });
        }
        let before = self.undo_snapshot(&format!("一刀切开 {} 个组件", targets.len()));
        let mut n = 0usize;
        for i in targets {
            if self.split_clip_no_undo(i, t).is_ok() {
                n += 1;
            }
        }
        self.clear_selection();
        self.loaded_clip = None;
        self.push_undo(before);
        Ok(format!("已在 {:.2} s 一刀切开 {} 个组件 · 每段可单独拖动 / 编辑", t, n))
    }

    /// 复制选中片段，副本放到播放头并选中。
    pub fn duplicate_selected(&mut self) -> Result<String, String> {
        let Some(i) = self.selected_clip else {
            return Err("先在时间线上点选一个组件片段".into());
        };
        let Some(c) = self.clips.get(i).cloned() else {
            self.selected_clip = None;
            return Err("选中的片段已经不存在".into());
        };
        let mut d = c.clone();
        d.start = snap_t(self.time).max(0.0);
        let name = d.layer_name(self.name_en);
        let before = self.undo_snapshot(&format!("复制组件「{}」", name));
        self.clips.push(d);
        self.selected_clip = Some(self.clips.len() - 1);
        self.selected_clips = vec![self.clips.len() - 1];
        self.push_undo(before);
        Ok(format!("已复制组件「{}」到 {:.2} s", name, self.clips[self.clips.len() - 1].start))
    }

    /// 复制选中片段到同一时间点的旁边（X 错开 `dx` 米），并选中副本。
    /// 「位置与大小」卡片里的「复制到旁边」用它：复制 + 挪开 = 同一时刻两处特效。
    pub fn duplicate_selected_offset(&mut self, dx: f32) -> Result<String, String> {
        let Some(i) = self.selected_clip else {
            return Err("先在时间线上点选一个组件片段，再点「复制到旁边」".into());
        };
        let Some(c) = self.clips.get(i).cloned() else {
            self.selected_clip = None;
            return Err("选中的片段已经不存在".into());
        };
        let name = c.layer_name(self.name_en);
        let mut d = c.clone();
        d.params.ox = (d.params.ox + dx).clamp(-5.0, 5.0);
        let before = self.undo_snapshot(&format!("复制组件「{}」", name));
        self.clips.push(d);
        self.selected_clip = Some(self.clips.len() - 1);
        self.selected_clips = vec![self.clips.len() - 1];
        self.push_undo(before);
        let nx = self.clips[self.clips.len() - 1].params.ox;
        Ok(format!("已复制「{}」一份放到旁边（X {:+.2} m）· 拖拽可继续挪", name, nx))
    }

    /// 复制选中片段 N 份并按 一排 / 纵列 / 环形 摆开；`stagger` = 副本之间的时间错开（秒/份，0 = 同一时刻）。
    /// 新副本整组选中，可一起拖、一起删；撤销一步。
    pub fn duplicate_array(
        &mut self,
        count: usize,
        layout: ArrayLayout,
        stagger: f32,
    ) -> Result<String, String> {
        let Some(i) = self.selected_clip else {
            return Err("先在时间线上点选一个组件片段，再点阵列复制".into());
        };
        let Some(c) = self.clips.get(i).cloned() else {
            return Err("选中的片段已经不存在".into());
        };
        let n = count.clamp(1, 12);
        let st = if stagger.is_finite() {
            stagger.clamp(0.0, 2.0)
        } else {
            0.0
        };
        let name = c.layer_name(self.name_en);
        let sc = if c.params.scale.is_finite() {
            c.params.scale.clamp(0.25, 4.0)
        } else {
            1.0
        };
        let spacing = (1.2 * sc.max(0.5)).min(9.0 / n as f32);
        let ring_r = (2.4 * sc.max(0.6)).clamp(0.9, 5.0);
        let before = self.undo_snapshot(&format!("复制 {} 份（{}）", n, layout.title()));
        let base = self.clips.len();
        for k in 0..n {
            let mut d = c.clone();
            // 第 k 份副本延后 (k+1)×错开，原片段不动：副本像阶梯一样依次出场
            if st > 1e-5 {
                d.start = ((c.start + (k + 1) as f32 * st).max(0.0) * 100.0).round() / 100.0;
            }
            match layout {
                ArrayLayout::Row => {
                    d.params.ox = c.params.ox + (k + 1) as f32 * spacing;
                }
                ArrayLayout::Column => {
                    d.params.oz = c.params.oz + (k + 1) as f32 * spacing;
                }
                ArrayLayout::Ring => {
                    let ang = k as f32 / n as f32 * std::f32::consts::TAU;
                    d.params.ox = c.params.ox + ring_r * ang.cos();
                    d.params.oz = c.params.oz + ring_r * ang.sin();
                }
            }
            d.params.ox = ((d.params.ox.clamp(-5.0, 5.0)) * 100.0).round() / 100.0;
            d.params.oz = ((d.params.oz.clamp(-5.0, 5.0)) * 100.0).round() / 100.0;
            self.clips.push(d);
        }
        self.selected_clips = (base..base + n).collect();
        self.selected_clip = Some(base + n - 1);
        self.push_undo(before);
        let tip = match layout {
            ArrayLayout::Row => format!("排成一排（间距 {:.2} m）", spacing),
            ArrayLayout::Column => format!("排成纵列（间距 {:.2} m）", spacing),
            ArrayLayout::Ring => format!("围成环形（半径 {:.2} m）", ring_r),
        };
        let tail = if st > 1e-5 {
            format!(" · 每份延后 {:.2} s", st)
        } else {
            String::new()
        };
        Ok(format!(
            "已复制 {} 份「{}」· {}{} · 连原来共 {} 个",
            n,
            name,
            tip,
            tail,
            n + 1
        ))
    }

    /// 把选中片段（多选时整组）的起点移到播放头。
    pub fn move_selected_to_playhead(&mut self) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再移到播放头"));
        }
        let before = self.undo_snapshot("移到播放头");
        let at = snap_t(self.time).max(0.0);
        let mut name = "";
        for &i in &idxs {
            if let Some(c) = self.clips.get_mut(i) {
                c.start = at;
                name = c.layer_name(self.name_en);
            }
        }
        let msg = if idxs.len() == 1 {
            format!("已移到播放头 {:.2} s：{}", at, name)
        } else {
            format!("已把 {} 个片段移到播放头 {:.2} s", idxs.len(), at)
        };
        self.commit_undo(Some(before));
        Ok(msg)
    }

    // ── 片段剪辑：层叠顺序 / 复制粘贴 / 键盘微移（第 32 轮）─────────

    /// 调整选中片段（多选 = 整组保持相对顺序）的层叠顺序：上移一层 / 下移一层 / 置顶 / 置底，一步撤销。
    /// 「上」= 片段表里更靠后 = 渲染更晚、盖在上面，视口点选也优先命中。
    pub fn reorder_selected(&mut self, how: LayerOrder) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选一个组件片段，再调层叠顺序".into());
        }
        let n = self.clips.len();
        if n < 2 {
            return Err("时间线上只有这一层，没有可以换位置的其它层".into());
        }
        let mut is_sel = vec![false; n];
        for &i in &idxs {
            is_sel[i] = true;
        }
        let mut order: Vec<usize> = (0..n).collect();
        match how {
            LayerOrder::Up => {
                // 从后往前扫：选中的块整体往右挪一格（挡在它上面的先让位）
                for p in (0..n.saturating_sub(1)).rev() {
                    if is_sel[order[p]] && !is_sel[order[p + 1]] {
                        order.swap(p, p + 1);
                    }
                }
            }
            LayerOrder::Down => {
                // 从前往后扫：选中的块整体往左挪一格
                for p in 1..n {
                    if is_sel[order[p]] && !is_sel[order[p - 1]] {
                        order.swap(p, p - 1);
                    }
                }
            }
            LayerOrder::Top => {
                // 稳定分组：没选中的保持原顺序在前，选中的（保持相对顺序）整体挪到最后
                order.sort_by_key(|&o| if is_sel[o] { 1 } else { 0 });
            }
            LayerOrder::Bottom => {
                order.sort_by_key(|&o| if is_sel[o] { 0 } else { 1 });
            }
        }
        // 已经挪不动了（置顶的再上移 / 全选整组）：给一句中文说明，不记撤销
        if order.iter().enumerate().all(|(p, &o)| p == o) {
            let up = matches!(how, LayerOrder::Up | LayerOrder::Top);
            let side = if up { "上层" } else { "下层" };
            return Err(if idxs.len() == 1 {
                format!("「{}」已经在最{}，没法再{}", self.clips[idxs[0]].layer_name(self.name_en), side, how.title())
            } else {
                format!("选中的 {} 个片段已经都在最{}，没法再{}", idxs.len(), side, how.title())
            });
        }
        let name = self.clips[idxs[0]].layer_name(self.name_en);
        let label = if idxs.len() == 1 {
            format!("{}「{}」", how.title(), name)
        } else {
            format!("{} {} 个片段", how.title(), idxs.len())
        };
        let before = self.undo_snapshot(&label);
        let mut new_pos = vec![0usize; n];
        for (p, &o) in order.iter().enumerate() {
            new_pos[o] = p;
        }
        let mut new_clips = Vec::with_capacity(n);
        for &o in &order {
            new_clips.push(self.clips[o].clone());
        }
        let prim_old = self.selected_clip.unwrap_or(idxs[0]);
        self.clips = new_clips;
        let mut sel_new: Vec<usize> = idxs.iter().map(|&i| new_pos[i]).collect();
        sel_new.sort_unstable();
        self.selected_clip = Some(new_pos[prim_old]);
        self.selected_clips = sel_new;
        self.loaded_clip = None;
        self.push_undo(before);
        let msg = if idxs.len() == 1 {
            let np = new_pos[idxs[0]];
            format!(
                "已{}「{}」· 现在从下往上第 {} / {} 层{}",
                how.title(),
                name,
                np + 1,
                n,
                if np + 1 == n { "（渲染最靠上）" } else { "" }
            )
        } else {
            format!("已{} {} 个片段 · 时间线共 {} 层", how.title(), idxs.len(), n)
        };
        Ok(msg)
    }

    /// 复制选中片段到剪贴板（多选保持相对时间；不落盘），随后 Ctrl+V 粘到播放头。
    pub fn copy_selected(&mut self) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先选中要复制的片段（点一下片段，或 Ctrl+A 全选）".into());
        }
        let items: Vec<VfxClip> = idxs.iter().map(|&i| self.clips[i].clone()).collect();
        let t0 = items.iter().map(|c| c.start).fold(f32::INFINITY, f32::min);
        let n = items.len();
        let name = items[0].layer_name(self.name_en);
        self.clip_clipboard = items;
        self.clip_clipboard_t0 = t0;
        Ok(if n == 1 {
            format!("已复制「{}」· 把播放头放到目标时间按 Ctrl+V 粘贴", name)
        } else {
            format!("已复制 {} 个片段（保持相对时间）· 把播放头放到目标时间按 Ctrl+V 粘贴", n)
        })
    }

    /// 把剪贴板里的片段粘到播放头：最早那段对齐播放头，多选保持相对时间差；粘贴出的片段整组选中，一步撤销。
    pub fn paste_clipboard(&mut self) -> Result<String, String> {
        if self.clip_clipboard.is_empty() {
            return Err("还没有复制过片段：先选中片段按 Ctrl+C".into());
        }
        let items = self.clip_clipboard.clone();
        let at = snap_t(self.time.max(0.0));
        let t0 = self.clip_clipboard_t0;
        let n = items.len();
        let label = if n == 1 {
            format!("粘贴组件「{}」", items[0].layer_name(self.name_en))
        } else {
            format!("粘贴 {} 个片段", n)
        };
        let before = self.undo_snapshot(&label);
        let base = self.clips.len();
        for mut c in items {
            c.start = snap_t((at + (c.start - t0)).max(0.0));
            self.clips.push(c);
        }
        self.selected_clips = (base..base + n).collect();
        self.selected_clip = Some(base + n - 1);
        self.push_undo(before);
        let name = self.clips[base].layer_name(self.name_en);
        Ok(if n == 1 {
            format!("已粘贴「{}」到 {:.2} s", name, at)
        } else {
            format!("已粘贴 {} 个片段到 {:.2} s（保持相对时间）", n, at)
        })
    }

    /// 键盘微移选中片段（多选整组一起移，保持相对时间）；`step` 秒，起点夹在 0 s 以上。
    /// 连续按（700 ms 内）合并成一步撤销。
    pub fn nudge_selected(&mut self, dir: i8, step: f32) -> Result<String, String> {
        let idxs = self.selected_list();
        if idxs.is_empty() {
            return Err("先在时间线上点选组件片段，再用 ← / → 微移".into());
        }
        if let n @ 1.. = self.locked_in(&idxs) {
            return Err(format!("选中的片段里有 {n} 段已锁定：先右键解锁再微移"));
        }
        let step = if step.is_finite() { step.abs() } else { 0.0 };
        let dirf = if dir < 0 { -1.0 } else { 1.0 };
        let min_start = idxs
            .iter()
            .map(|&i| self.clips[i].start)
            .fold(f32::INFINITY, f32::min);
        let mut d = dirf * step;
        if min_start + d < 0.0 {
            d = -min_start;
        }
        if d.abs() < 1e-4 {
            return Err("已经贴在 0.00 s 了，没法再往前".into());
        }
        let name = self.clips[idxs[0]].layer_name(self.name_en);
        let label = if idxs.len() == 1 {
            format!("微移组件「{}」", name)
        } else {
            format!("微移 {} 个片段", idxs.len())
        };
        let before = self.undo_snapshot(&label);
        for &i in &idxs {
            let c = &mut self.clips[i];
            // 按 0.01 s 取整，避免 0.05 的步长被 0.02 的吸附网格吃掉
            c.start = (((c.start + d).max(0.0)) * 100.0).round() / 100.0;
        }
        self.push_param_undo(before);
        let r2 = |v: f32| (v * 100.0).round() / 100.0;
        let first = r2(self.clips[idxs[0]].start);
        Ok(if idxs.len() == 1 {
            format!(
                "已{} {:.2} s：「{}」起点 {:.2} s",
                if dirf < 0.0 { "左移" } else { "右移" },
                d.abs(),
                name,
                first
            )
        } else {
            format!(
                "已{} {:.2} s：{} 个片段（最早起点 {:.2} s）",
                if dirf < 0.0 { "左移" } else { "右移" },
                d.abs(),
                idxs.len(),
                first
            )
        })
    }

    pub fn clear_timeline(&mut self) -> usize {
        let n = self.clips.len();
        if n > 0 {
            let before = self.undo_snapshot("清空时间线");
            self.push_undo(before);
        }
        self.clips.clear();
        self.selected_clip = None;
        self.selected_clips.clear();
        self.loaded_clip = None;
        self.drag = None;
        n
    }

    /// 第 56 轮：某层当前是否参与预览渲染（隐藏优先；孤立时只显示那一层）。
    pub fn layer_visible(&self, kind: usize, layer: usize) -> bool {
        if layer == WHOLE_LAYER {
            // 整套特效：整段隐藏 / 孤立另一套 → 整段不可见；否则按未隐藏的真实层任意可见判定
            if self.hidden_layers.contains(&(kind, WHOLE_LAYER)) {
                return false;
            }
            if let Some((ik, il)) = self.isolate_layer {
                if ik != kind {
                    return false;
                }
                if il == WHOLE_LAYER {
                    return paint::layers_of(kind)
                        .iter()
                        .enumerate()
                        .any(|(l, _)| self.layer_visible(kind, l));
                }
                return self.layer_visible(kind, il);
            }
            return paint::layers_of(kind)
                .iter()
                .enumerate()
                .any(|(l, _)| !self.hidden_layers.contains(&(kind, l)));
        }
        if self.hidden_layers.contains(&(kind, layer))
            || self.hidden_layers.contains(&(kind, WHOLE_LAYER))
        {
            return false;
        }
        match self.isolate_layer {
            Some(iso) => iso == (kind, layer) || iso == (kind, WHOLE_LAYER),
            None => true,
        }
    }

    /// 第 56 轮：某层是否被临时隐藏。
    pub fn layer_hidden(&self, kind: usize, layer: usize) -> bool {
        self.hidden_layers.contains(&(kind, layer))
    }

    /// 第 56 轮：隐藏 / 显示某层（右侧分层条与视口共用）。返回是否真的改变了状态。
    pub fn set_layer_hidden(&mut self, kind: usize, layer: usize, hide: bool) -> bool {
        let key = (kind, layer);
        let had = self.hidden_layers.contains(&key);
        if hide && !had {
            self.hidden_layers.push(key);
            if self.isolate_layer == Some(key) {
                self.isolate_layer = None;
            }
            true
        } else if !hide && had {
            self.hidden_layers.retain(|k| *k != key);
            true
        } else {
            false
        }
    }

    /// 第 56 轮：右键点层：隐藏 ↔ 显示。返回切换后的「是否隐藏」。
    pub fn toggle_layer_hidden(&mut self, kind: usize, layer: usize) -> bool {
        let hide = !self.layer_hidden(kind, layer);
        self.set_layer_hidden(kind, layer, hide);
        hide
    }

    /// 第 56 轮：只显示某一层（孤立选择）；顺带把这层从隐藏表里拿掉。
    pub fn isolate_layer_only(&mut self, kind: usize, layer: usize) -> bool {
        self.hidden_layers.retain(|k| *k != (kind, layer));
        self.isolate_layer = Some((kind, layer));
        true
    }

    /// 第 76 轮：当前是否有「隐藏 / 孤立层」过滤（决定顶部是否常驻显示全部入口）。
    pub fn has_layer_view_filter(&self) -> bool {
        self.isolate_layer.is_some() || !self.hidden_layers.is_empty()
    }

    /// 第 56 轮：清掉隐藏 / 孤立，恢复整套特效显示；返回是否原本有过滤。
    pub fn clear_layer_view_filter(&mut self) -> bool {
        let had = self.has_layer_view_filter();
        self.isolate_layer = None;
        self.hidden_layers.clear();
        had
    }

    /// 给视口合成用的片段列表。
    /// 第 72 轮：整套特效片段（`is_whole`）按各真实层的可见性逐位算 layers 掩码，不预先拆成逐层片段。
    pub fn render_clips(&self) -> Vec<paint::RenderClip> {
        self.clips
            .iter()
            .map(|c| {
                let (params, hidden) = if c.is_whole() {
                    let mut p = c.params.clone();
                    let mut mask = 0u32;
                    if self.layer_visible(c.kind, WHOLE_LAYER) {
                        for (l, _) in paint::layers_of(c.kind).iter().enumerate() {
                            if self.layer_visible(c.kind, l) {
                                mask |= 1u32 << l;
                            }
                        }
                    }
                    p.layers = mask;
                    let hidden = mask == 0;
                    (p, hidden)
                } else {
                    (c.params.clone(), !self.layer_visible(c.kind, c.layer))
                };
                paint::RenderClip {
                    params,
                    start: c.start,
                    dur: c.dur,
                    offset: c.offset,
                    fade_in: c.fade_in,
                    fade_out: c.fade_out,
                    speed: c.speed,
                    curve: VfxClip::clamp_curve(c.curve),
                    reverse: c.reverse,
                    fade_curve: VfxClip::clamp_fade_curve(c.fade_curve),
                    fade_out_curve: VfxClip::clamp_out_fade_curve(c.fade_out_curve),
                    keys: c.keys.clone(),
                    hidden,
                    tex_override: c.tex_override.clone(),
                    tex_sheet: c.tex_sheet.clamped(),
                }
            })
            .collect()
    }

    /// 右键特效卡 / 按 X 的菜单：列出全部组件层；选中组件后顶部多一项「删除选中组件」。
    pub fn layer_menu_items(&self, kind: usize) -> Vec<crate::cmd::CtxItem> {
        use crate::cmd::{CtxItem, Exec};
        let mut items = Vec::new();
        if let Some(c) = self.selected_clip.and_then(|i| self.clips.get(i)) {
            items.push(
                CtxItem::new(
                    format!("删除选中组件 · {}", c.layer_name(self.name_en)),
                    Exec::VfxClipDelete,
                )
                .key("Del"),
            );
            let same_layer = self
                .clips
                .iter()
                .filter(|x| x.kind == c.kind && x.layer == c.layer)
                .count();
            if same_layer > 1 {
                items.push(CtxItem::new(
                    format!("删除整层「{}」全部 {} 段", c.layer_name(self.name_en), same_layer),
                    Exec::VfxLayerDelete(c.kind, c.layer),
                ));
            }
        }
        for (l, d) in paint::layers_of(kind).iter().enumerate() {
            let n = self
                .clips
                .iter()
                .filter(|c| c.kind == kind && c.layer == l)
                .count();
            let checked = self
                .selected_clip
                .and_then(|i| self.clips.get(i))
                .map_or(false, |c| c.kind == kind && c.layer == l);
            let label = if n > 1 {
                format!("选中组件 · {} ×{}", d.name, n)
            } else {
                format!("选中组件 · {}", d.name)
            };
            items.push(CtxItem::new(label, Exec::VfxLayerSelect(kind, l)).checked(checked));
        }
        // 归入分类：整套特效也能放进任意分类
        for (ci, c) in self.categories.iter().enumerate() {
            if auto_cat(&c.name) != AutoCat::None {
                continue;
            }
            let inside = self.effect_in_cat(ci, kind);
            items.push(
                CtxItem::new(
                    if inside {
                        format!("移出「{}」", c.name)
                    } else {
                        format!("归入「{}」", c.name)
                    },
                    Exec::VfxEffectCatToggle(ci, kind),
                )
                .checked(inside),
            );
        }
        items.push(CtxItem::new("清空时间线", Exec::VfxClearTimeline));
        items
    }

    /// 右键时间线片段的菜单（只带播放头菜单项；测试也走这里）。
    #[cfg(test)]
    pub fn clip_menu_items(&self, idx: usize) -> Vec<crate::cmd::CtxItem> {
        self.clip_menu_items_at(idx, None)
    }

    /// 右键时间线片段（带右键点击时间）：首项多一个「在此处切开（x.xx s）」。
    pub fn clip_menu_items_at(
        &self,
        idx: usize,
        at_t: Option<f32>,
    ) -> Vec<crate::cmd::CtxItem> {
        use crate::cmd::{CtxItem, Exec};
        let mut items = Vec::new();
        let n_sel = self.selected_list().len();
        if let Some(c) = self.clips.get(idx) {
            if c.is_whole() {
                items.push(
                    CtxItem::new("选中此整套特效", Exec::VfxClipSelect(idx))
                        .checked(self.selected_clip == Some(idx)),
                );
                items.push(CtxItem::new(
                    format!(
                        "拆分为 {} 个独立图层（拆开后逐个调整 / 裁剪）",
                        paint::layers_of(c.kind).len()
                    ),
                    Exec::VfxWholeExplode,
                ));
            } else {
                items.push(
                    CtxItem::new(
                        if n_sel > 1 {
                            format!("只选中此组件（已选 {} 个）", n_sel)
                        } else {
                            "选中此组件".to_string()
                        },
                        Exec::VfxLayerSelect(c.kind, c.layer),
                    )
                    .checked(self.selected_clip == Some(idx)),
                );
            }
            // 第 55 轮：右键落点直接在片段里 → 首项「在此处切开」，不用先拖播放头
            if let Some(t0) = at_t {
                let t0 = snap_t(t0);
                if !c.locked && t0 > c.start + 0.06 && t0 < c.end() - 0.06 {
                    items.push(CtxItem::new(
                        format!("在此处切开（{:.2} s）", t0),
                        Exec::VfxClipSplitAt(idx, t0),
                    ));
                }
            }
            let under_playhead = self
                .clips
                .iter()
                .filter(|x| !x.locked && self.time > x.start + 0.05 && self.time < x.end() - 0.05)
                .count();
            items.push(CtxItem::new("在播放头分割", Exec::VfxClipSplit).key("S"));
            if under_playhead > 1 {
                items.push(
                    CtxItem::new(
                        format!(
                            "在播放头一刀切开全部 {} 个组件（{:.2} s）",
                            under_playhead, self.time
                        ),
                        Exec::VfxClipSplitAll,
                    )
                    .key("Shift+S"),
                );
            }
            items.push(CtxItem::new("复制一份到播放头", Exec::VfxClipDuplicate));
            items.push(CtxItem::new("移到播放头", Exec::VfxClipToPlayhead));
            items.push(CtxItem::new("复制片段", Exec::VfxClipCopy).key("Ctrl+C"));
            let paste_label = match self.clip_clipboard.len() {
                0 => "粘贴到播放头".to_string(),
                1 => format!("粘贴「{}」到播放头", self.clip_clipboard[0].layer_name(self.name_en)),
                m => format!("粘贴 {} 个片段到播放头", m),
            };
            items.push(CtxItem::new(paste_label, Exec::VfxClipPaste).key("Ctrl+V"));
            // 第 40 轮：打组 / 取消打组 / 锁定解锁
            if n_sel > 1 {
                items.push(CtxItem::new(
                    format!("把选中的 {} 个片段打组（拖动整组一起移）", n_sel),
                    Exec::VfxClipGroup,
                ));
            }
            if c.group != 0 {
                items.push(CtxItem::new(
                    format!("取消打组（当前 组 {}）", c.group),
                    Exec::VfxClipUngroup,
                ));
            }
            items.push(CtxItem::new(
                if c.locked {
                    "解锁此片段（恢复拖动 / 裁剪 / 分割 / 删除）"
                } else {
                    "锁定此片段（不能拖动 / 裁剪 / 分割 / 删除）"
                },
                Exec::VfxClipLock(!c.locked),
            ));
            items.push(
                CtxItem::new("上移一层（盖到上面）", Exec::VfxClipOrder(LayerOrder::Up)).key("Ctrl+]"),
            );
            items.push(
                CtxItem::new("下移一层（压到下面）", Exec::VfxClipOrder(LayerOrder::Down))
                    .key("Ctrl+["),
            );
            items.push(CtxItem::new("置顶（最靠上）", Exec::VfxClipOrder(LayerOrder::Top)));
            items.push(CtxItem::new("置底（最靠下）", Exec::VfxClipOrder(LayerOrder::Bottom)));
            // 第 33 轮：有淡入 / 淡出时给一键清除
            if c.fade_in > 1e-4 || c.fade_out > 1e-4 {
                items.push(CtxItem::new(
                    format!("清除淡入淡出（{:.2} / {:.2} s）", c.fade_in, c.fade_out),
                    Exec::VfxClipFadeClear,
                ));
            }
            // 第 34 轮：速度不是 1× 时给一键归原速
            if (c.speed - 1.0).abs() > 1e-4 {
                items.push(CtxItem::new(
                    format!("速度归 1×（当前 {:.2}×）", c.speed),
                    Exec::VfxClipSpeedReset,
                ));
            }
            // 第 36 轮：倒放开关 + 曲线 / 速度一键复原
            items.push(CtxItem::new(
                if c.reverse {
                    "取消倒放（恢复正向播放）"
                } else {
                    "倒放此片段（从尾播到头）"
                },
                Exec::VfxClipReverse,
            ));
            if c.curve != 0 || (c.speed - 1.0).abs() > 1e-4 || c.reverse {
                items.push(CtxItem::new(
                    format!(
                        "恢复原速 · 匀速 · 正向（当前 {:.2}× / {}）",
                        VfxClip::clamp_speed(c.speed),
                        VfxClip::curve_name(c.curve)
                    ),
                    Exec::VfxClipMotionReset,
                ));
            }
            items.push(
                CtxItem::new(
                    if n_sel > 1 {
                        format!("删除选中的 {} 个片段", n_sel)
                    } else {
                        format!("删除此组件 · {}", c.layer_name(self.name_en))
                    },
                    Exec::VfxClipDelete,
                )
                .key("Del"),
            );
        }
        let cnt = self.dup_count.round().clamp(1.0, 12.0) as usize;
        items.push(CtxItem::new("全选片段", Exec::VfxClipSelectAll).key("Ctrl+A"));
        items.push(CtxItem::new(
            format!("复制 {} 份 · 排成一排（往右）", cnt),
            Exec::VfxClipArrayRow,
        ));
        items.push(CtxItem::new(
            format!("复制 {} 份 · 排成纵列（往里）", cnt),
            Exec::VfxClipArrayColumn,
        ));
        items.push(CtxItem::new(
            format!("复制 {} 份 · 围成环形", cnt),
            Exec::VfxClipArrayRing,
        ));
        items.push(CtxItem::new("清空时间线", Exec::VfxClearTimeline));
        items
    }

    /// 当前选中特效的模拟参数快照（预览视口与选中卡片缩略图共用）。
    pub fn preview_params(&self) -> paint::VfxParams {
        let e = self.current();
        paint::VfxParams {
            color: self.color,
            hue: self.hue,
            sat: self.sat,
            warm: self.warm,
            ox: self.ox,
            oz: self.oz,
            scale: self.scale,
            rot: self.rot,
            blend: self.blend & 3,
            hi: self.hi,
            hi_amt: self.hi_amt,
            kind: self.selected,
            layers: paint::all_layers(self.selected),
            gain_mul: 1.0,
            dur: e.dur,
            shape: self.shape % 4,
            radius: self.radius,
            rate: self.rate,
            lifetime: self.lifetime,
            speed_p: self.speed_p,
            size: self.size,
            count: self.count,
            brightness: self.brightness,
            noise: self.noise,
            turbulence: self.turbulence,
            gravity: self.gravity,
            trail: self.trail,
            floor_fx: paint::clamp_floor_fx(self.floor_fx),
            floor_delay: paint::clamp_floor_delay(self.floor_delay),
            floor_radius: paint::clamp_floor_radius(self.floor_radius),
            floor_power: paint::clamp_floor_power(self.floor_power),
            floor_tint: self.floor_tint,
            uv_crop: crate::vfx_render::UV_CROP_FULL,
        }
    }

    /// 卡片缩略图参数：选中的特效跟随右侧滑块，其余按各自类别的默认参数模拟。
    pub fn thumb_params(&self, idx: usize) -> paint::VfxParams {
        if idx == self.selected {
            self.preview_params()
        } else {
            self.effects
                .get(idx)
                .map(effect_default_params)
                .unwrap_or_else(|| self.preview_params())
        }
    }

    /// 切换特效：刷新时间并载入该特效的默认发射器 / 粒子参数，保证初始预览就是它的最佳状态。
    pub fn select(&mut self, idx: usize) {
        if idx >= self.effects.len() {
            // 懒加载：外部特效还没补进来时先加载再选
            self.ensure_lib_loaded();
        }
        if idx >= self.effects.len() {
            return;
        }
        // 第 70 轮：记入最近打开（最新在前，最多 16 条）
        let rk = self.effects[idx].key.to_string();
        self.recent_keys.retain(|k| k != &rk);
        self.recent_keys.insert(0, rk);
        self.recent_keys.truncate(16);
        let before = self.undo_snapshot(&format!("打开「{}」", self.effects[idx].display_name(self.name_en)));
        self.selected = idx;
        self.time = 0.0;
        self.playing = true;
        let p = effect_default_params(&self.effects[idx]);
        self.color = p.color;
        self.hue = p.hue;
        self.sat = p.sat;
        self.warm = p.warm;
        self.ox = 0.0;
        self.oz = 0.0;
        self.scale = 1.0;
        self.rot = 0.0;
        self.blend = p.blend & 3;
        self.hi = p.hi;
        self.hi_amt = p.hi_amt;
        self.shape = p.shape;
        self.radius = p.radius;
        self.rate = p.rate;
        self.lifetime = p.lifetime;
        self.speed_p = p.speed_p;
        self.size = p.size;
        self.count = p.count;
        self.brightness = p.brightness;
        self.noise = p.noise;
        self.turbulence = p.turbulence;
        self.gravity = p.gravity;
        self.trail = p.trail;
        self.floor_fx = p.floor_fx;
        self.floor_delay = p.floor_delay;
        self.floor_radius = p.floor_radius;
        self.floor_power = p.floor_power;
        self.floor_tint = p.floor_tint;
        // 打开「整套特效」：时间线只保留 1 个整套片段，不自动拆层（第 72 轮）
        self.rebuild_clips();
        self.commit_undo(Some(before));
    }

    /// 把预设套到当前参数（范围与体检建议一致：生命周期 0.05–3 s、亮度 0.05–2、正数参数保持为正）。
    pub fn apply_preset(&mut self, p: &VfxPreset) {
        self.hue = if p.hue.is_finite() { p.hue.clamp(-180.0, 180.0) } else { 0.0 };
        self.sat = if p.sat.is_finite() { p.sat.clamp(0.0, 2.0) } else { 1.0 };
        self.warm = if p.warm.is_finite() { p.warm.clamp(-1.0, 1.0) } else { 0.0 };
        if let Some(c) = p.color {
            self.color = c;
        }
        self.shape = p.shape % 4;
        self.radius = p.radius.clamp(0.01, 64.0);
        self.rate = p.rate.clamp(1.0, 500.0);
        self.lifetime = p.lifetime.clamp(0.05, 3.0);
        self.speed_p = p.speed_p.clamp(0.0, 40.0);
        self.size = p.size.clamp(0.01, 4.0);
        self.count = p.count.clamp(1.0, 2000.0);
        self.brightness = p.brightness.clamp(0.05, 2.0);
        self.noise = p.noise.clamp(0.0, 3.0);
        self.turbulence = p.turbulence.clamp(0.0, 3.0);
        self.gravity = p.gravity.clamp(-10.0, 10.0);
        self.trail = p.trail.clamp(0.0, 1.0);
    }

    pub fn current(&self) -> &Effect {
        &self.effects[self.selected]
    }

    pub fn duration(&self) -> f32 {
        self.effects
            .get(self.selected)
            .map(|e| e.dur)
            .unwrap_or(1.0)
    }

    /// 发射器 / 粒子 / 材质 / 高级 参数全部回到默认值（特效卡右键、特效菜单、体检修复共用）。
    pub fn reset_params(&mut self) {
        let p = self
            .effects
            .get(self.selected)
            .map(effect_default_params)
            .unwrap_or_else(|| {
                effect_default_params(&Effect {
                    name: "火焰",
                    zh: "火焰",
                    en: "Flame",
                    key: KIND_KEYS[0],
                    dur: 1.2,
                    size_mb: 2.4,
                    color: [255, 150, 60],
                    kind: 0,
                    source: 0,
                })
            });
        self.color = p.color;
        self.hue = p.hue;
        self.sat = p.sat;
        self.warm = p.warm;
        self.ox = p.ox;
        self.oz = p.oz;
        self.scale = p.scale;
        self.rot = crate::vfx_render::clamp_rot(p.rot);
        self.blend = p.blend & 3;
        self.hi = p.hi;
        self.hi_amt = p.hi_amt;
        self.shape = p.shape;
        self.radius = p.radius;
        self.rate = p.rate;
        self.lifetime = p.lifetime;
        self.speed_p = p.speed_p;
        self.size = p.size;
        self.count = p.count;
        self.brightness = p.brightness;
        self.noise = p.noise;
        self.turbulence = p.turbulence;
        self.gravity = p.gravity;
        self.trail = p.trail;
        self.floor_fx = p.floor_fx;
        self.floor_delay = p.floor_delay;
        self.floor_radius = p.floor_radius;
        self.floor_power = p.floor_power;
        self.floor_tint = p.floor_tint;
    }

    /// 按 key 选中特效（找不到返回 false）。测试 / 截图钩子用。
    pub fn select_by_key(&mut self, key: &str) -> bool {
        self.ensure_lib_loaded();
        if let Some(i) = self.effects.iter().position(|e| e.key == key) {
            self.select(i);
            true
        } else {
            false
        }
    }

    /// 按名字 / key 模糊查第一个外部特效并选中（测试 / 截图钩子用）。
    pub fn select_by_query(&mut self, q: &str) -> bool {
        self.ensure_lib_loaded();
        let toks = search_tokens(q);
        if toks.is_empty() {
            return false;
        }
        if let Some(i) = self.effects.iter().position(|e| effect_matches_tokens(e, &toks)) {
            self.select(i);
            true
        } else {
            false
        }
    }

    /// 指定特效的卡片高光时刻（秒），供截图钩子与测试使用。
    pub fn hero_time_of(&self, kind: usize) -> f32 {
        let dur = self.effects.get(kind).map(|e| e.dur).unwrap_or(1.2);
        hero_time(kind, dur)
    }

    pub fn tick(&mut self, dt: f32) {
        if !self.playing {
            return;
        }
        let dur = self.timeline_duration();
        // 第 40 轮：循环区间（开启且有入 / 出点）优先；否则整条时间线 0..dur
        let (a, b) = match self.loop_range() {
            Some((a, b)) if self.loop_on => (a, b),
            _ => (0.0, dur),
        };
        let span = (b - a).max(0.01);
        let dir = if self.reverse_play { -1.0 } else { 1.0 };
        self.time += dt * self.speed * dir;
        if self.time > b {
            if self.looping {
                self.time = a + (self.time - a) % span;
            } else {
                self.time = b;
                self.playing = false;
            }
        } else if self.time < a {
            if self.looping {
                self.time = b - ((a - self.time) % span);
            } else {
                self.time = a;
                self.playing = false;
            }
        }
    }
}

/// 第 71 轮：万套级组合特效（combo:）名字长，卡片主标题拆出「画风·配色·形态」、动势预设放副标题，
/// 避免 8 个预设同名前缀被卡片宽度裁掉；悬停提示仍用完整名字。
fn combo_card_parts(e: &Effect, name_en: bool) -> Option<(String, String)> {
    if !e.key.starts_with("combo:") {
        return None;
    }
    let dn = e.display_name(name_en);
    if name_en {
        let (body, preset) = dn.rsplit_once(" - ")?;
        let main = body.rsplit_once(" - ").map(|(_, m)| m).unwrap_or(body);
        Some((main.to_string(), preset.to_string()))
    } else {
        let (main, preset) = dn.rsplit_once('·')?;
        Some((main.trim_end_matches('·').to_string(), preset.to_string()))
    }
}

fn effect_card(
    ui: &mut Ui,
    theme: &Theme,
    e: &Effect,
    name_en: bool,
    selected: bool,
    fav: bool,
    width: f32,
    params: &paint::VfxParams,
    t_base: f32,
) -> (egui::Response, bool) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 112.0), Sense::click());
    let hovered = resp.hovered();
    let bg = if selected {
        Colors::alpha(theme.colors.accent, 24)
    } else if hovered {
        theme.colors.bg_hover
    } else {
        theme.colors.bg_raised
    };
    let stroke = if selected {
        theme.colors.accent
    } else {
        theme.colors.line
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, stroke),
        StrokeKind::Inside,
    );

    // 缩略图：和主视口同一套分层配方；未选中用各自的高光帧，悬停 / 选中时实时播放
    let thumb = Rect::from_min_max(
        rect.min + egui::vec2(6.0, 6.0),
        egui::pos2(rect.right() - 6.0, rect.top() + 72.0),
    );
    let col = Color32::from_rgb(e.color[0], e.color[1], e.color[2]);
    let p = ui.painter_at(thumb);
    let tt = if hovered {
        ui.ctx().request_repaint();
        ui.ctx().input(|i| i.time) as f32
    } else {
        t_base
    };
    paint::vfx_thumb(&p, thumb, params, tt);
    ui.painter().rect_stroke(
        thumb,
        CornerRadius::same(6),
        Stroke::new(
            1.0_f32,
            Colors::alpha(col, if hovered { 110 } else { 36 }),
        ),
        StrokeKind::Inside,
    );

    // 名字一行、时长 / 大小一行靠左叠放：卡片变窄也不会和名字叠字（超长名字截断，完整名字在悬停提示里）
    let dn = e.display_name(name_en);
    let (label_src, combo_preset) = match combo_card_parts(e, name_en) {
        Some((main, preset)) => (main, Some(preset)),
        None => (dn.to_string(), None),
    };
    let label: String = fit_card_label(&label_src, 18);
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.bottom() - 24.0),
        Align2::LEFT_BOTTOM,
        &label,
        FontId::proportional(12.0),
        theme.colors.text_1,
    );
    let src_lbl = match e.source {
        0 => "原生",
        1 => "引擎",
        2 => "序列帧",
        3 => "像素",
        4 => "写实",
        5 => "二次元",
        6 => "风格化",
        7 => "着色器",
        8 => "Godot",
        9 => "Unity",
        10 => "UE",
        _ => "其它",
    };
    let sub_line = match &combo_preset {
        Some(p) => format!("{:.2}s · {} · {}", e.dur, src_lbl, p),
        None => format!("{:.2}s · {}", e.dur, src_lbl),
    };
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.bottom() - 7.0),
        Align2::LEFT_BOTTOM,
        sub_line,
        FontId::proportional(9.5),
        theme.colors.text_3,
    );
    // 第 73 轮：实时着色器卡片左上角「GLSL」徽标
    if e.source == 7 {
        let badge = Rect::from_min_size(
            egui::pos2(thumb.left() + 6.0, thumb.top() + 5.0),
            egui::vec2(46.0, 16.0),
        );
        ui.painter().rect_filled(
            badge,
            5.0,
            egui::Color32::from_rgba_unmultiplied(8, 30, 46, 220),
        );
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            "GLSL 实时",
            FontId::proportional(8.8),
            egui::Color32::from_rgb(110, 225, 255),
        );
    }
    // 第 70 轮：卡片右上角「藏」收藏开关（点击只切换收藏，不打开特效）
    let star_rect = Rect::from_min_size(
        egui::pos2(thumb.right() - 25.0, thumb.top() + 5.0),
        egui::vec2(20.0, 17.0),
    );
    let star_resp = ui.interact(
        star_rect,
        ui.id().with(("vfx_fav", e.key)),
        Sense::click(),
    );
    let star_hot = star_resp.hovered();
    ui.painter().rect_filled(
        star_rect,
        CornerRadius::same(4),
        if fav {
            Colors::alpha(theme.colors.accent, 210)
        } else if star_hot {
            Color32::from_rgba_unmultiplied(16, 14, 12, 225)
        } else {
            Color32::from_rgba_unmultiplied(16, 14, 12, 165)
        },
    );
    ui.painter().rect_stroke(
        star_rect,
        CornerRadius::same(4),
        Stroke::new(
            1.0_f32,
            if fav {
                theme.colors.accent
            } else {
                Colors::alpha(theme.colors.text_1, if star_hot { 120 } else { 50 })
            },
        ),
        StrokeKind::Inside,
    );
    ui.painter().text(
        star_rect.center(),
        Align2::CENTER_CENTER,
        "藏",
        FontId::proportional(9.5),
        if fav {
            Color32::from_rgb(26, 15, 7)
        } else {
            theme.colors.text_1
        },
    );
    let star_clicked = star_resp
        .on_hover_text(if fav {
            "已收藏 · 点击取消收藏"
        } else {
            "收藏这套特效（左栏「收藏」可快速筛出）"
        })
        .clicked();
    let card_resp = resp.on_hover_text(format!(
        "{} · {:.2}s · {:.1} MB · {} · 点击打开整套 · 悬停实时预览",
        dn, e.dur, e.size_mb, src_lbl
    ));
    (card_resp, star_clicked)
}

/// 引擎特效单层组件的「高光帧」：引擎层各自有寿命，按该层出生后 45% 取，避免在 0.95 s 拍到已经消失的层。
fn comp_hero_time(kind: usize, layer: usize, dur: f32) -> f32 {
    if kind >= 8 {
        if let Some(ext) = crate::vfx_lib::lib().effects.get(kind - 8) {
            if ext.sheet.is_none() {
                if let Some(l) = ext.layers.get(layer) {
                    return (l.offset + l.life * 0.45).clamp(0.04, dur.max(0.05));
                }
            }
        }
    }
    hero_time(kind, dur)
}

/// 每个特效的「高光帧」：未选中且未悬停时卡片静态预览停在这一刻，保证爆发型特效不会画成空帧。
fn hero_time(idx: usize, dur: f32) -> f32 {
    match idx {
        0 => 0.55,
        1 => 0.32,
        2 => 0.34,
        3 => 1.20,
        4 => 1.50,
        5 => 0.90,
        6 => 0.80,
        7 => 0.28,
        _ => {
            // 外部特效：引擎层取库里按可见度峰值算出的高光时刻，序列帧 / 兜底取 38% 处
            if let Some(ext) = crate::vfx_lib::lib().effects.get(idx.saturating_sub(8)) {
                ext.hero.clamp(0.04, dur.max(0.04))
            } else {
                (dur * 0.38).clamp(0.12, dur.max(0.12))
            }
        }
    }
}

/// 卡片单行名字截断：超出 `max_chars` 保留前 `max_chars-1` 个字符 + 省略号，完整名字看悬停提示。
fn fit_card_label(name: &str, max_chars: usize) -> String {
    if max_chars == 0 || name.chars().count() <= max_chars {
        return name.to_string();
    }
    let mut s: String = name.chars().take(max_chars.saturating_sub(1)).collect();
    s.push('…');
    s
}

/// 搜索关键词（第 50 轮）：普通子串词，或 `/正则/`（大小写不敏感；写坏的 `/.../` 当普通子串）。
#[derive(Clone, Debug)]
enum SearchToken {
    Plain(String),
    Re(regex::Regex),
}

/// 关键词是否全部命中：普通词对拼接后的整段文本做子串匹配；`/正则/` 对各字段逐个匹配
/// （这样 `/^flam.$/` 的锚点只针对单个名字，而不是拼起来的长串）。
fn tokens_match_fields(fields: &[&str], tokens: &[SearchToken]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let joined = fields.join(" ").to_lowercase();
    tokens.iter().all(|t| match t {
        SearchToken::Plain(s) => joined.contains(s.as_str()),
        SearchToken::Re(re) => fields.iter().any(|f| re.is_match(f)),
    })
}

/// 中文名的拼音后缀：全拼 + 首字母（如 火焰 → " huoyan hy"）；没有拼音数据返回空串。
fn pinyin_suffix(zh: &str) -> String {
    let (py, pyi) = crate::vfx_pinyin::lookup(zh);
    if py.is_empty() {
        String::new()
    } else {
        format!(" {py} {pyi}")
    }
}

/// 第 60 轮：左栏按名称排序用的键。
/// 中文模式取整串拼音（查不到的表项退化为汉字本身）；English 模式取小写英文名。
fn lib_sort_name_key(zh: &str, en: &str, name_en: bool) -> String {
    if name_en {
        return en.to_ascii_lowercase();
    }
    let (py, _) = crate::vfx_pinyin::lookup(zh);
    if py.is_empty() {
        zh.to_string()
    } else {
        py.to_string()
    }
}

/// 搜索框按空白切成小写关键词（全部命中才算匹配，支持「引擎 fire」「huoyan」「/^火.」这种多词筛选）。
fn search_tokens(q: &str) -> Vec<SearchToken> {
    q.split_whitespace()
        .filter(|s| !s.is_empty())
        .map(|raw| {
            if raw.len() >= 3 && raw.starts_with('/') && raw.ends_with('/') {
                let pat = &raw[1..raw.len() - 1];
                if let Ok(re) = regex::RegexBuilder::new(pat).case_insensitive(true).build() {
                    return SearchToken::Re(re);
                }
            }
            SearchToken::Plain(raw.to_lowercase())
        })
        .collect()
}

/// 来源搜索词：让搜索框能按来源筛（引擎 / 像素），不用再加筛选控件。
fn source_search_words(source: u8) -> &'static str {
    match source {
        0 => "原生 native",
        1 => "引擎 engine effekseer",
        2 => "像素 pixel pvfx 序列帧",
        3 => "像素 pixel 序列帧",
        4 => "写实 realistic",
        5 => "二次元 anime",
        6 => "风格化 stylized",
        7 => "着色器 shader glsl 实时 程序",
        8 => "godot 戈多 引擎 粒子",
        9 => "unity 优尼提 u3d 粒子",
        10 => "ue unreal 虚幻 尼亚加拉 niagara 粒子",
        _ => "其它",
    }
}

/// 总特效是否命中全部关键词：名字 / key / 来源词 / 拼音全拼与首字母任一匹配即可。
fn effect_matches_tokens(e: &Effect, tokens: &[SearchToken]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let (py, pyi) = crate::vfx_pinyin::lookup(&e.zh);
    let fields = [
        e.name,
        e.zh,
        e.en,
        e.key,
        source_search_words(e.source),
        py,
        pyi,
    ];
    tokens_match_fields(&fields, tokens)
}

/// 组件是否命中全部关键词：组件名 / 所属特效名（小写）/ 特效 key（小写）/ 来源词 / 拼音。
fn comp_matches_tokens(
    comp_name: &str,
    effect_name_lc: &str,
    effect_key_lc: &str,
    source: u8,
    tokens: &[SearchToken],
) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let fields = [
        comp_name,
        effect_name_lc,
        effect_key_lc,
        source_search_words(source),
    ];
    tokens_match_fields(&fields, tokens)
}

fn dc(rgb: [u8; 3]) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

/// 调色色板：16 个常用主色，一键切换（名称, RGB）。
const COLOR_SWATCHES: [(&str, [u8; 3]); 16] = [
    ("烈焰橙", [255, 150, 60]),
    ("赤红", [255, 84, 64]),
    ("熔金", [255, 205, 96]),
    ("松绿", [120, 230, 140]),
    ("青翠", [64, 220, 190]),
    ("冰蓝", [120, 200, 255]),
    ("靛蓝", [110, 120, 255]),
    ("紫罗兰", [176, 120, 255]),
    ("品红", [255, 96, 200]),
    ("樱粉", [255, 150, 190]),
    ("雪白", [235, 240, 246]),
    ("银灰", [178, 186, 198]),
    ("暗金", [212, 168, 96]),
    ("青灰", [130, 160, 170]),
    ("暗红", [150, 40, 52]),
    ("毒绿", [160, 230, 60]),
];

/// 高光色色板：8 个常用高光色（名称, RGB）。
const HI_SWATCHES: [(&str, [u8; 3]); 8] = [
    ("暖白", [255, 250, 235]),
    ("纯白", [255, 255, 255]),
    ("金", [255, 214, 120]),
    ("橙", [255, 150, 70]),
    ("赤红", [255, 90, 70]),
    ("青", [120, 235, 255]),
    ("蓝", [130, 160, 255]),
    ("紫", [200, 140, 255]),
];

/// 第 77 轮 · 内容拆分精确缩略图：在 `inner` 里按 UV 矩形算出保留区（UV 左上为 0,0）。
/// 之前按 2×2 象限整格高亮，切成左 25–50% 时仍把整个左上格点亮，和文字标签对不上；
/// 现在底图保留 2×2 参考格，高亮叠加真实保留矩形（四分之一会显示成一条窄竖条）。
fn crop_keep_rect(inner: Rect, uv: [f32;4]) -> Rect {
    let c = crate::vfx_render::clamp_uv_crop(uv);
    Rect::from_min_max(
        egui::pos2(inner.left() + inner.width() * c[0], inner.top() + inner.height() * c[1]),
        egui::pos2(inner.left() + inner.width() * c[2], inner.top() + inner.height() * c[3]),
    )
}

/// 第 70 轮 · 内容拆分 2×2 状态图：2×2 参考格上精确高亮当前保留区域（UV 左上为 0,0）。
fn crop_mini_map(ui: &mut Ui, theme: &Theme, uv: Option<[f32;4]>) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), Sense::hover());
    let p = ui.painter_at(rect);
    let cur = crate::vfx_render::clamp_uv_crop(uv.unwrap_or(crate::vfx_render::UV_CROP_FULL));
    let inner = rect.shrink(2.0);
    p.rect_filled(
        inner,
        CornerRadius::same(2),
        Color32::from_rgba_unmultiplied(255, 255, 255, 12),
    );
    // 2×2 参考格（不切开保留区，只用细线标出四个象限）
    let mid = inner.center();
    let grid = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 34));
    p.line_segment([egui::pos2(mid.x, inner.top()), egui::pos2(mid.x, inner.bottom())], grid);
    p.line_segment([egui::pos2(inner.left(), mid.y), egui::pos2(inner.right(), mid.y)], grid);
    let keep = crop_keep_rect(inner, cur);
    if keep.width() > 0.4 && keep.height() > 0.4 {
        p.rect_filled(
            keep,
            CornerRadius::same(1),
            Colors::alpha(theme.colors.accent, 190),
        );
        p.rect_stroke(
            keep,
            CornerRadius::same(1),
            Stroke::new(1.0_f32, Colors::alpha(theme.colors.accent, 245)),
            StrokeKind::Inside,
        );
    }
    p.rect_stroke(
        rect,
        CornerRadius::same(3),
        Stroke::new(1.0_f32, theme.colors.line),
        StrokeKind::Inside,
    );
    let label = VfxState::crop_label(cur);
    resp.on_hover_text(format!("材质保留区域：{}（高亮区域 = 保留）", label))
}

fn color_swatch(ui: &mut Ui, theme: &Theme, rgb: [u8; 3], selected: bool, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(22.0, 16.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(5),
            Stroke::new(1.4_f32, theme.colors.text_1),
            StrokeKind::Outside,
        );
    }
    p.rect_filled(rect, CornerRadius::same(4), dc(rgb));
    p.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0_f32, Colors::alpha(Color32::BLACK, 96)),
        StrokeKind::Inside,
    );
    let resp = resp.on_hover_text(tip);
    if ui.ctx().input(|i| i.pointer.any_down()) && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// 自绘渐变滑块：一整条渐变色带 + 圆形滑块 + 右对齐读数，点击 / 拖动直接改值。
#[allow(clippy::too_many_arguments)]
fn grad_slider(
    ui: &mut Ui,
    theme: &Theme,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    stops: &[Color32],
    fmt: impl Fn(f32) -> String,
    tip: &str,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        w::prop_label(ui, theme, label, 58.0);
        let vw = 46.0;
        let bw = (ui.available_width() - vw - 6.0).max(80.0);
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(bw, 18.0), Sense::click_and_drag());
        let bar = Rect::from_min_max(
            egui::pos2(rect.left(), rect.top() + 3.0),
            egui::pos2(rect.right(), rect.bottom() - 3.0),
        );
        let p = ui.painter();
        let n = stops.len().saturating_sub(1).max(1);
        for i in 0..n {
            let x0 = bar.left() + bar.width() * i as f32 / n as f32;
            let x1 = bar.left() + bar.width() * (i + 1) as f32 / n as f32 + 0.5;
            w::hgradient(
                p,
                Rect::from_min_max(egui::pos2(x0, bar.top()), egui::pos2(x1.min(bar.right()), bar.bottom())),
                stops[i],
                stops[i + 1],
            );
        }
        p.rect_stroke(
            bar,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, theme.colors.line_strong),
            StrokeKind::Inside,
        );
        if resp.clicked() || resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let t = ((pos.x - bar.left()) / bar.width().max(1.0)).clamp(0.0, 1.0);
                let nv = min + (max - min) * t;
                if (nv - *value).abs() > 1e-4 {
                    *value = nv;
                    changed = true;
                }
            }
        }
        let t = ((*value - min) / (max - min)).clamp(0.0, 1.0);
        let kx = bar.left() + t * bar.width();
        let ky = bar.center().y;
        p.circle_filled(egui::pos2(kx, ky), 7.0, Color32::from_rgb(248, 244, 238));
        p.circle_filled(egui::pos2(kx, ky), 4.6, stops[((t * n as f32).round() as usize).min(n)]);
        p.circle_stroke(
            egui::pos2(kx, ky),
            7.0,
            Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 170)),
        );
        ui.allocate_ui_with_layout(
            egui::vec2(vw, 18.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.label(w::dim(theme, fmt(*value)));
            },
        );
        let _ = resp.on_hover_text(tip);
    });
    changed
}

/// 主色相条：整圈色环铺成彩条，点 / 拖直接改主色相（保留当前饱和度与明度，过灰的基色自动补色）。
fn hue_strip(ui: &mut Ui, theme: &Theme, color: &mut [u8; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        w::prop_label(ui, theme, "主色相", 58.0);
        let vw = 46.0;
        let bw = (ui.available_width() - vw - 6.0).max(80.0);
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(bw, 18.0), Sense::click_and_drag());
        let bar = Rect::from_min_max(
            egui::pos2(rect.left(), rect.top() + 3.0),
            egui::pos2(rect.right(), rect.bottom() - 3.0),
        );
        let p = ui.painter();
        let n = 24;
        for i in 0..n {
            let h0 = 360.0 * i as f32 / n as f32;
            let h1 = 360.0 * (i + 1) as f32 / n as f32;
            let x0 = bar.left() + bar.width() * i as f32 / n as f32;
            let x1 = bar.left() + bar.width() * (i + 1) as f32 / n as f32 + 0.5;
            w::hgradient(
                p,
                Rect::from_min_max(
                    egui::pos2(x0, bar.top()),
                    egui::pos2(x1.min(bar.right()), bar.bottom()),
                ),
                dc(paint::hsv_to_rgb(h0, 0.84, 1.0)),
                dc(paint::hsv_to_rgb(h1, 0.84, 1.0)),
            );
        }
        p.rect_stroke(
            bar,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, theme.colors.line_strong),
            StrokeKind::Inside,
        );
        if resp.clicked() || resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let t = ((pos.x - bar.left()) / bar.width().max(1.0)).clamp(0.0, 1.0);
                let (_, s, v) = paint::rgb_to_hsv(*color);
                let nc = paint::hsv_to_rgb(t * 360.0, s.max(0.62), v.max(0.78));
                if nc != *color {
                    *color = nc;
                    changed = true;
                }
            }
        }
        let (h, _, _) = paint::rgb_to_hsv(*color);
        let kx = bar.left() + (h / 360.0).clamp(0.0, 1.0) * bar.width();
        let ky = bar.center().y;
        p.circle_filled(egui::pos2(kx, ky), 6.5, dc(*color));
        p.circle_stroke(egui::pos2(kx, ky), 6.5, Stroke::new(1.6_f32, Color32::WHITE));
        p.circle_stroke(
            egui::pos2(kx, ky),
            7.6,
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 170)),
        );
        ui.allocate_ui_with_layout(
            egui::vec2(vw, 18.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.label(w::dim(theme, format!("H {:.0}°", h)));
            },
        );
        let _ = resp.on_hover_text("沿色环连续挑主色相：0° 红 → 60° 黄 → 120° 绿 → 180° 青 → 240° 蓝 → 300° 紫");
    });
    changed
}

fn gradient_bar(ui: &mut Ui, theme: &Theme, c: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 18.0), Sense::hover());
    let p = ui.painter();
    let stops = [
        Color32::from_rgb(255, 246, 225),
        c,
        Color32::from_rgb(
            (c.r() as f32 * 0.45) as u8,
            (c.g() as f32 * 0.30) as u8,
            (c.b() as f32 * 0.22) as u8,
        ),
        Color32::from_rgb(0x14, 0x10, 0x0D),
    ];
    for i in 0..3 {
        let x0 = rect.left() + rect.width() * i as f32 / 3.0;
        let x1 = rect.left() + rect.width() * (i + 1) as f32 / 3.0;
        let seg = Rect::from_min_max(egui::pos2(x0, rect.top()), egui::pos2(x1, rect.bottom()));
        w::hgradient(p, seg, stops[i], stops[i + 1]);
    }
    p.rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(1.0_f32, theme.colors.line_strong),
        StrokeKind::Inside,
    );
    for t in [0.0f32, 0.55, 1.0] {
        let x = rect.left() + 8.0 + t * (rect.width() - 16.0);
        let cy = rect.bottom() + 7.0;
        p.circle_filled(egui::pos2(x, cy), 3.5, Color32::WHITE);
        p.circle_stroke(
            egui::pos2(x, cy),
            3.5,
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 160)),
        );
    }
    ui.add_space(6.0);
}

/// 时间线左侧轨道名列宽。
const TL_NAME_W: f32 = 78.0;

/// 时间线几何：3 条类型轨道（光效 / 粒子 / 法阵）→ 每条轨内按区间贪心分泳道 → 片段矩形。
struct TlGeom {
    x0: f32,
    ww: f32,
    rows_top: f32,
    row_h: f32,
    track_row0: [usize; 3],
    track_lanes: [usize; 3],
    clip_rects: Vec<(usize, Rect)>,
}

fn tl_geom(area: Rect, dur: f32, clips: &[VfxClip], view_start: f32, view_span: f32) -> TlGeom {
    let x0 = area.left() + TL_NAME_W;
    let x1 = area.right() - 12.0;
    let ww = (x1 - x0).max(20.0);
    let rows_top = area.top() + 24.0;
    // 底部留 14px 给平移条
    let rows_bottom = area.bottom() - 14.0;
    let mut order: Vec<usize> = (0..clips.len()).collect();
    order.sort_by(|&a, &b| {
        clips[a]
            .start
            .total_cmp(&clips[b].start)
            .then(a.cmp(&b))
    });
    let mut lane_end: [Vec<f32>; 3] = Default::default();
    let mut lane_of = vec![0usize; clips.len()];
    let mut track_of = vec![0usize; clips.len()];
    for &i in &order {
        let c = &clips[i];
        let tr = c.track().min(paint::TRACK_NAMES.len() - 1);
        track_of[i] = tr;
        let ends = &mut lane_end[tr];
        let mut placed = false;
        for (l, e) in ends.iter_mut().enumerate() {
            if *e <= c.start + 1e-3 {
                *e = c.end();
                lane_of[i] = l;
                placed = true;
                break;
            }
        }
        if !placed {
            ends.push(c.end());
            lane_of[i] = ends.len() - 1;
        }
    }
    let mut track_lanes = [0usize; 3];
    let mut track_row0 = [0usize; 3];
    let mut acc = 0usize;
    for t in 0..3 {
        track_row0[t] = acc;
        track_lanes[t] = lane_end[t].len().max(1);
        acc += track_lanes[t];
    }
    let lane_total = acc.max(1);
    let row_h = ((rows_bottom - rows_top) / lane_total as f32).clamp(12.0, 28.0);
    let _ = dur;
    let span = view_span.max(0.05);
    let mut clip_rects = Vec::with_capacity(clips.len());
    for i in 0..clips.len() {
        let c = &clips[i];
        let lane = track_row0[track_of[i]] + lane_of[i];
        let y0 = rows_top + lane as f32 * row_h + 2.0;
        let y1 = rows_top + (lane + 1) as f32 * row_h - 2.0;
        let rx0 = x0 + ((c.start - view_start) / span) * ww;
        let rx1 = x0 + ((c.end() - view_start) / span) * ww;
        clip_rects.push((
            i,
            Rect::from_min_max(
                egui::pos2(rx0, y0),
                egui::pos2(rx1.max(rx0 + 4.0), y1.max(y0 + 8.0)),
            ),
        ));
    }
    TlGeom {
        x0,
        ww,
        rows_top,
        row_h,
        track_row0,
        track_lanes,
        clip_rects,
    }
}

/// 时间线拖动吸附（第 31 轮）：一组片段整体横移 `raw_dt` 秒时，用主拖片段的左右两条边
/// 去贴其它片段边缘 / 播放头 / 0 点，阈值 `thresh` 秒内吸上去。
/// 返回 `(修正后的位移, 吸到的那个时间点)`；没吸上时第二项为 None。
fn snap_group_dt(
    clips: &[VfxClip],
    group: &[(usize, f32, f32)],
    primary: (f32, f32),
    raw_dt: f32,
    playhead: f32,
    thresh: f32,
) -> (f32, Option<f32>) {
    let (ps, pd) = primary;
    let mut edges: Vec<f32> = vec![playhead, 0.0];
    for (i, c) in clips.iter().enumerate() {
        if group.iter().any(|(k, _, _)| *k == i) {
            continue;
        }
        edges.push(c.start);
        edges.push(c.end());
    }
    let mut best: Option<(f32, f32, f32)> = None; // (距离, 需要的修正量, 贴到的时间)
    for e in edges {
        for edge in [ps + raw_dt, ps + raw_dt + pd] {
            let d = e - edge;
            if d.abs() <= thresh && best.map_or(true, |(bd, _, _)| d.abs() < bd) {
                best = Some((d.abs(), d, e));
            }
        }
    }
    match best {
        Some((_, d, e)) => (raw_dt + d, Some(e)),
        None => (raw_dt, None),
    }
}

/// 把整组位移写回片段表（起点吸到 0.02 s 栅格并夹在 `[0, max_start]`）。
fn apply_group_dt(clips: &mut [VfxClip], group: &[(usize, f32, f32)], dt: f32, max_start: f32) {
    for &(i, s0, _) in group {
        if let Some(c) = clips.get_mut(i) {
            c.start = snap_t(s0 + dt).clamp(0.0, max_start.max(0.0));
        }
    }
}

/// 裁剪片段时单条边的吸附：贴其它片段的左右边缘 / 播放头 / 0 点，吸不上就按 0.02 s 栅格。
fn snap_edge_t(clips: &[VfxClip], skip: usize, t: f32, playhead: f32, thresh: f32) -> (f32, Option<f32>) {
    let mut best: Option<(f32, f32)> = None;
    let mut consider = |e: f32| {
        let d = (e - t).abs();
        if d <= thresh && best.map_or(true, |(bd, _)| d < bd) {
            best = Some((d, e));
        }
    };
    consider(0.0);
    consider(playhead);
    for (i, c) in clips.iter().enumerate() {
        if i == skip {
            continue;
        }
        consider(c.start);
        consider(c.end());
    }
    match best {
        Some((_, e)) => (e, Some(e)),
        None => (snap_t(t), None),
    }
}

/// 组件库卡片：缩略图 = 这个组件单独一层（含高光帧 / 悬停播放），点一下加到时间线播放头。
/// 卡片上只写组件名字，不挂类别 / 轨道副标题（分类只在左侧分类栏里看）。
#[allow(clippy::too_many_arguments)]
fn component_card(
    ui: &mut Ui,
    theme: &Theme,
    name: &str,
    effect_name: &str,
    color: [u8; 3],
    params: &paint::VfxParams,
    t_base: f32,
    width: f32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 86.0), Sense::click());
    let hovered = resp.hovered();
    let bg = if hovered {
        theme.colors.bg_hover
    } else {
        theme.colors.bg_raised
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(
            1.0_f32,
            if hovered { theme.colors.accent } else { theme.colors.line },
        ),
        StrokeKind::Inside,
    );
    let thumb = Rect::from_min_max(
        rect.min + egui::vec2(5.0, 5.0),
        egui::pos2(rect.right() - 5.0, rect.top() + 58.0),
    );
    if ui.clip_rect().intersects(thumb) {
        let col = Color32::from_rgb(color[0], color[1], color[2]);
        let p = ui.painter_at(thumb);
        let tt = if hovered {
            ui.ctx().request_repaint();
            ui.ctx().input(|i| i.time) as f32
        } else {
            t_base
        };
        paint::vfx_thumb(&p, thumb, params, tt);
        ui.painter().rect_stroke(
            thumb,
            CornerRadius::same(5),
            Stroke::new(1.0_f32, Colors::alpha(col, if hovered { 110 } else { 36 })),
            StrokeKind::Inside,
        );
    }
    // 名字直接写在缩略图下方那一条的正中，只此一行，没有第二行副标题；超长名字截断并放进悬停提示
    let name_y = rect.top() + 58.0 + (rect.bottom() - (rect.top() + 58.0)) * 0.5;
    let label = fit_card_label(name, 16);
    ui.painter().text(
        egui::pos2(rect.left() + 8.0, name_y),
        Align2::LEFT_CENTER,
        &label,
        FontId::proportional(12.0),
        theme.colors.text_1,
    );
    resp.on_hover_text(format!(
        "所属：{}｜点击添加 · 右键更多",
        effect_name
    ))
}

impl EditorApp {
    pub fn show_vfx(&mut self, ctx: &egui::Context, theme: &Theme) {
        // v0.79.0：进入特效工作区才补全外部特效库（懒加载）
        self.vfx.ensure_lib_loaded();
        if !self.zen {
            self.vfx_bottom_panel(ctx, theme);
            self.vfx_timeline_panel(ctx, theme);
            self.vfx_left_panel(ctx, theme);
            self.vfx_right_panel(ctx, theme);
        }
        self.vfx_center(ctx, theme);
        if !self.zen {
            self.vfx_export_window(ctx, theme);
        }
    }

    /// 第 37 轮：特效导出面板（挂在顶栏「导出 ▼」上——不另设重复入口）。
    /// 导出进行中时面板改成底部中间的一条进度窗（压在时间线上方，不会被视口截屏截进去）。
    fn vfx_export_window(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.vfx.export.open && self.vfx.export_job.is_none() {
            return;
        }
        if self.vfx.export.open && self.vfx.export_job.is_none() {
            // 首次展开：时长默认跟当前时间线一样长
            if self.vfx.export.seconds <= 0.0 {
                self.vfx.export.seconds = 1.2;
            }
        }
        let running = self.vfx.export_job.is_some();
        let win0 = egui::Window::new("导出特效动画")
            .collapsible(false)
            .resizable(false)
            .title_bar(!running)
            .default_width(330.0);
        let win = if running {
            win0.anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -150.0))
        } else {
            win0.anchor(egui::Align2::RIGHT_TOP, egui::vec2(-336.0, 50.0))
        };
        let mut start = false;
        let mut cancel = false;
        let mut close = false;
        let mut open_folder = false;
        let mut copy_path = false;
        let cfg_before = self.vfx.export.to_text();
        win.show(ctx, |ui| {
            ui.set_max_width(332.0);
            if let Some(job) = self.vfx.export_job.as_ref() {
                ui.label(
                    egui::RichText::new(job.progress_text())
                        .size(12.5)
                        .color(theme.colors.text_1),
                );
                let frac = if job.total > 0 {
                    job.done as f32 / job.total as f32
                } else {
                    0.0
                };
                ui.add(egui::ProgressBar::new(frac).desired_width(300.0).show_percentage());
                ui.add_space(4.0);
                if w::chip(ui, theme, "取消导出", false).clicked() {
                    cancel = true;
                }
                return;
            }
            ui.horizontal_wrapped(|ui| {
                w::prop_label(ui, theme, "格式", 46.0);
                for (f, nm) in [
                    (0u8, "GIF 动图"),
                    (1, "PNG 序列帧"),
                    (2, "GIF+PNG"),
                    (3, "MP4 视频"),
                    (4, "WebM 视频"),
                ] {
                    if w::chip(ui, theme, nm, self.vfx.export.format == f)
                        .on_hover_text(match f {
                            1 => "逐帧存 PNG：<输出目录>/<特效>_<宽>x<高>_<帧率>fps_frames/frame_0001.png …",
                            2 => "GIF 动图 + 逐帧 PNG 都出一份",
                            3 => "H.264 MP4 视频（需要 ffmpeg：PATH / 程序同目录 / tools 目录，或下面手填路径）",
                            4 => "VP9 WebM 视频（需要 ffmpeg：PATH / 程序同目录 / tools 目录，或下面手填路径）",
                            _ => "循环播放的 GIF 动图：<输出目录>/<特效>_<宽>x<高>_<帧率>fps.gif",
                        })
                        .clicked()
                    {
                        self.vfx.export.format = f;
                    }
                }
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "帧率", 46.0);
                for v in [12u32, 24, 30] {
                    if w::chip(ui, theme, &format!("{} fps", v), self.vfx.export.fps == v)
                        .on_hover_text("每秒截多少帧（6–30 fps；帧率越高越流畅、文件越大）")
                        .clicked()
                    {
                        self.vfx.export.fps = v;
                    }
                }
            });
            // 第 40 轮：设了循环区间且开启时，时长默认跟区间（入点起算，长度 = 出点 − 入点）
            let loop_rng = if self.vfx.loop_on { self.vfx.loop_range() } else { None };
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "时长", 46.0);
                if let Some((a, b)) = loop_rng {
                    ui.label(
                        egui::RichText::new(format!("{:.2} s", b - a))
                            .size(12.0)
                            .color(theme.colors.accent),
                    );
                    let frames = ((b - a) * self.vfx.export.fps.max(1) as f32).round().clamp(1.0, 240.0) as usize;
                    ui.label(w::dim(theme, format!("跟循环区间 {:.2}–{:.2} s · 共 {} 帧", a, b, frames)));
                } else {
                    let r = w::drag_value(ui, &mut self.vfx.export.seconds, 0.02, 64.0);
                    if r.changed() {
                        self.vfx.export.seconds =
                            crate::vfx_export::VfxExportCfg::clamp_seconds(self.vfx.export.seconds);
                    }
                    ui.label(w::dim(theme, "s（0.20–30）"));
                    ui.label(w::dim(
                        theme,
                        format!("共 {} 帧", self.vfx.export.frame_count()),
                    ));
                }
            });
            // 第 74 轮：分辨率预设（固定 1080p / 720p / 竖屏 / 方形，或跟随视口尺寸倍数）
            ui.horizontal_wrapped(|ui| {
                w::prop_label(ui, theme, "分辨率", 46.0);
                for r in 0u8..5 {
                    if w::chip(
                        ui,
                        theme,
                        crate::vfx_export::res_name(r),
                        self.vfx.export.res == r,
                    )
                    .on_hover_text(match r {
                        0 => "按视口截图输出，可用下面「尺寸」倍数缩放",
                        1 => "固定 1920×1080（16:9，画幅自动锁定并显示裁剪框）",
                        2 => "固定 1280×720（16:9，画幅自动锁定并显示裁剪框）",
                        3 => "固定 1080×1920（9:16 竖屏）",
                        _ => "固定 1080×1080（1:1 方形）",
                    })
                    .clicked()
                    {
                        self.vfx.export.res = r;
                        self.vfx.export.aspect = crate::vfx_export::res_aspect(r);
                        self.vfx.crop_drag = None;
                    }
                }
            });
            if let Some((rw, rh)) = crate::vfx_export::res_dims(self.vfx.export.res) {
                ui.label(w::dim(
                    theme,
                    format!(
                        "固定输出 {rw}×{rh} · 画幅 {}",
                        crate::vfx_export::aspect_name(self.vfx.export.aspect)
                    ),
                ));
            } else {
                ui.horizontal(|ui| {
                    w::prop_label(ui, theme, "尺寸", 46.0);
                    for (sc, nm) in [(0.5f32, "0.5×"), (1.0, "1×"), (1.5, "1.5×"), (2.0, "2×")] {
                        if w::chip(ui, theme, nm, (self.vfx.export.scale - sc).abs() < 1e-3)
                            .on_hover_text(
                                "按视口截图的倍数输出：0.5× 更小更快，2× 放大更清晰（GIF 渐变色带也更少）",
                            )
                            .clicked()
                        {
                            self.vfx.export.scale = sc;
                        }
                    }
                    ui.label(w::dim(theme, format!("{:.2} 倍", self.vfx.export.scale)));
                });
                // 第 40 轮：画幅预设 + 视口裁剪框（选 16:9 / 9:16 / 1:1 后视口出现可拖裁剪框）
                ui.horizontal(|ui| {
                    w::prop_label(ui, theme, "画幅", 46.0);
                    for a in 0u8..4 {
                        if w::chip(
                            ui,
                            theme,
                            crate::vfx_export::aspect_name(a),
                            self.vfx.export.aspect == a,
                        )
                        .on_hover_text(match a {
                            0 => "按整个视口原始比例导出（不裁剪）",
                            1 => "16:9 宽屏：视口里出现裁剪框，拖动可移动裁剪中心",
                            2 => "9:16 竖屏：视口里出现裁剪框，拖动可移动裁剪中心",
                            _ => "1:1 方形：视口里出现裁剪框，拖动可移动裁剪中心",
                        })
                        .clicked()
                        {
                            self.vfx.export.aspect = a;
                            self.vfx.crop_drag = None;
                        }
                    }
                });
            }
            if self.vfx.export.aspect != 0 {
                ui.horizontal(|ui| {
                    ui.add_space(46.0);
                    ui.label(w::dim(
                        theme,
                        format!(
                            "裁剪框中心 {:.0}% / {:.0}% · 在视口里拖裁剪框移动",
                            self.vfx.export.crop_cx * 100.0,
                            self.vfx.export.crop_cy * 100.0
                        ),
                    ));
                    if (self.vfx.export.crop_cx - 0.5).abs() > 1e-3
                        || (self.vfx.export.crop_cy - 0.5).abs() > 1e-3
                    {
                        if w::chip(ui, theme, "居中", false)
                            .on_hover_text("裁剪框回到视口正中")
                            .clicked()
                        {
                            self.vfx.export.crop_cx = 0.5;
                            self.vfx.export.crop_cy = 0.5;
                        }
                    }
                });
            }
            if crate::vfx_export::is_video_format(self.vfx.export.format) {
                ui.horizontal_wrapped(|ui| {
                    w::prop_label(ui, theme, "码率", 46.0);
                    for mb in [4u32, 8, 16, 30] {
                        let kbps = mb * 1000;
                        if w::chip(ui, theme, &format!("{mb} Mbps"), self.vfx.export.bitrate_kbps == kbps)
                            .on_hover_text("视频平均码率：越高越清晰、文件越大（默认 8 Mbps）")
                            .clicked()
                        {
                            self.vfx.export.bitrate_kbps = kbps;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    w::prop_label(ui, theme, "FFmpeg", 46.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.vfx.export.ffmpeg)
                            .desired_width(190.0)
                            .hint_text("留空 = 自动检测 PATH / 同目录"),
                    );
                });
                let found = crate::vfx_export::find_ffmpeg(&self.vfx.export.ffmpeg);
                match found {
                    Some(p) => ui.label(w::dim(theme, format!("已找到 ffmpeg：{}", p.display()))),
                    None => ui.label(
                        egui::RichText::new(
                            "未找到 ffmpeg：请安装并加入 PATH，或把 ffmpeg.exe 放到编辑器同目录，或手填路径",
                        )
                        .size(10.5)
                        .color(theme.colors.warn),
                    ),
                };
            }
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "目录", 46.0);
                let hint = crate::persist::data_dir()
                    .join("exports")
                    .display()
                    .to_string();
                ui.add(
                    egui::TextEdit::singleline(&mut self.vfx.export.dir)
                        .desired_width(170.0)
                        .hint_text("留空 = 数据目录/exports"),
                );
                let _ = hint;
            });
            let stem = export_stem(self.vfx.selected);
            let dir = self.vfx.export.out_dir();
            let fmt = self.vfx.export.format;
            let fps_show = self.vfx.export.fps.max(6);
            let name_tpl = format!("{stem}_<宽>x<高>_{fps_show}fps");
            let target = match fmt {
                1 => format!("{}/{}_frames/", dir.display(), name_tpl),
                2 => format!("{}/{}.gif + {}_frames/", dir.display(), name_tpl, name_tpl),
                3 => format!("{}/{}.mp4", dir.display(), name_tpl),
                4 => format!("{}/{}.webm", dir.display(), name_tpl),
                _ => format!("{}/{}.gif", dir.display(), name_tpl),
            };
            ui.label(w::dim(theme, format!("输出：{target}")));
            ui.label(w::dim(
                theme,
                "逐帧截取视口里的合成画面（不含选中框 / 操作提示）；导出期间画面会自动按帧推进。",
            ));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if w::accent_button(ui, theme, "开始导出").clicked() {
                    start = true;
                }
                if w::chip(ui, theme, "收起", false).clicked() {
                    close = true;
                }
            });
            // 第 40 轮：上次导出完成提示 +「打开所在文件夹」「复制路径」
            if let Some(done) = self.vfx.last_export.as_ref() {
                ui.add_space(6.0);
                ui.separator();
                ui.label(
                    egui::RichText::new(format!("上次导出：{}", done.summary))
                        .size(11.0)
                        .color(theme.colors.text_2),
                );
                ui.horizontal(|ui| {
                    if w::chip(ui, theme, "打开所在文件夹", false)
                        .on_hover_text(format!("在文件管理器里打开 {}", done.open_dir.display()))
                        .clicked()
                    {
                        open_folder = true;
                    }
                    if w::chip(ui, theme, "复制路径", false)
                        .on_hover_text(format!("复制到剪贴板：{}", done.copy_path.display()))
                        .clicked()
                    {
                        copy_path = true;
                    }
                });
            }
        });
        if self.vfx.export.to_text() != cfg_before {
            self.vfx.export.save();
        }
        if open_folder {
            if let Some(done) = self.vfx.last_export.as_ref() {
                crate::vfx_export::reveal_in_explorer(&done.open_dir);
            }
        }
        if copy_path {
            if let Some(done) = self.vfx.last_export.as_ref() {
                let p = done.copy_path.display().to_string();
                ctx.copy_text(p.clone());
                self.toast(format!("已复制路径：{p}"));
            }
        }
        if start {
            match self.vfx.begin_export() {
                Ok(m) => self.toast(m),
                Err(e) => self.toast(e),
            }
        }
        if cancel {
            let m = self.vfx.cancel_export();
            self.toast(m);
        }
        if close {
            self.vfx.export.open = false;
        }
    }

    /// 快捷键 X：在鼠标位置打开当前特效的分层菜单（选中 / 删除组件）。
    pub fn vfx_open_layer_menu(&mut self, ctx: &egui::Context) {
        let k = self
            .vfx
            .selected
            .min(self.vfx.effects.len().saturating_sub(1));
        let items = self.vfx.layer_menu_items(k);
        let pos = ctx
            .input(|i| i.pointer.latest_pos())
            .unwrap_or_else(|| ctx.screen_rect().center());
        let name = self.vfx.effects[k].display_name(self.vfx.name_en);
        self.ctx_menu
            .open_at(pos, format!("特效 · {} · 拆分组件", name), items);
    }

    // ── 底部标签：输出 / 性能 / 资源 ─────────────────────────────
    fn vfx_bottom_panel(&mut self, ctx: &egui::Context, theme: &Theme) {
        // 第 58 轮：底栏压成单行（页签 + 当前页摘要同一行），把高度还给主舞台。
        egui::TopBottomPanel::bottom("vfx_bottom")
            .resizable(true)
            .default_height(46.0)
            .height_range(40.0..=160.0)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                w::paint_panel_bg(ui, theme);
                w::hairline(
                    ui.painter(),
                    rect.left_top(),
                    rect.right_top(),
                    theme.colors.line,
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    for (i, t) in ["输出", "性能", "资源"].iter().enumerate() {
                        let sel = self.vfx.bottom_tab == i;
                        if w::chip(ui, theme, t, sel).clicked() {
                            self.vfx.bottom_tab = i;
                        }
                    }
                    ui.separator();
                    let text = match self.vfx.bottom_tab {
                        0 => format!(
                            "[信息] 已加载 · 时长 {:.2} s · 时间线 {} 个片段 · 3 条轨道",
                            self.vfx.timeline_duration(),
                            self.vfx.clips.len()
                        ),
                        1 => {
                            let p = self.vfx.preview_params();
                            let budget = p.rate * p.count;
                            format!(
                                "模拟粒子 {} ｜ 发射 {:.0} 个/秒 ｜ 存活 {:.2} s ｜ 发射预算 {:.0}/12000 粒/秒",
                                p.live_count(),
                                p.rate,
                                p.lifetime,
                                budget
                            )
                        }
                        _ => {
                            let n = |src: u8| self.vfx.effects.iter().filter(|e| e.source == src).count();
                            let tex_n = crate::vfx_lib::lib().textures.len();
                            let layer_n: usize = crate::vfx_lib::lib()
                                .effects
                                .iter()
                                .map(|e| e.layers.len())
                                .sum();
                            format!(
                                "特效库：{} 套（原生 {} · 引擎 {} · 序列帧 {} · 像素 {} · 写实 {} · 二次元 {} · 风格化 {} · 着色器 {} · Godot {} · Unity {} · UE {}）｜ 贴图 {} 张 ｜ 外部组件 {} 个",
                                self.vfx.effects.len(),
                                n(0),
                                n(1),
                                n(2),
                                n(3),
                                n(4),
                                n(5),
                                n(6),
                                n(7),
                                n(8),
                                n(9),
                                n(10),
                                tex_n,
                                layer_n
                            )
                        }
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(text)
                                .size(11.5)
                                .color(theme.colors.text_2)
                                .monospace(),
                        )
                        .truncate(),
                    );
                });
            });
    }

    // ── 时间线（视口下方，剪辑式合成轨道，可拖高）────────────────────
    fn vfx_timeline_panel(&mut self, ctx: &egui::Context, theme: &Theme) {
        egui::TopBottomPanel::bottom("vfx_timeline")
            .resizable(true)
            .default_height(252.0)
            .height_range(190.0..=460.0)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                // 面板高度按内容收缩：先声明吃满默认高度，之后拖动改高才不会被内容量压回去
                ui.set_min_height(ui.available_height());
                w::paint_panel_bg(ui, theme);
                w::hairline(
                    ui.painter(),
                    rect.left_top(),
                    rect.right_top(),
                    theme.colors.line,
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    let label = if self.vfx.playing { "⏸" } else { "▶" };
                    if ui
                        .add(
                            Button::new(
                                RichText::new(label)
                                    .size(12.0)
                                    .color(Color32::from_rgb(26, 15, 7)),
                            )
                            .fill(theme.colors.accent),
                        )
                        .on_hover_text(crate::cmd::tip(crate::cmd::Cmd::VfxPlayPause))
                        .clicked()
                    {
                        self.vfx.playing = !self.vfx.playing;
                    }
                    if ui
                        .add(Button::new(RichText::new("↺").size(12.0)))
                        .on_hover_text(format!(
                            "{}\n从 0.00 s 重新播放",
                            crate::cmd::tip(crate::cmd::Cmd::VfxRewind)
                        ))
                        .clicked()
                    {
                        self.vfx.time = 0.0;
                        self.vfx.playing = true;
                    }
                    let dur = self.vfx.timeline_duration();
                    ui.label(
                        RichText::new(format!("{:.2} / {:.2} s", self.vfx.time, dur))
                            .monospace()
                            .size(12.0)
                            .color(theme.colors.text_2),
                    );
                    if w::chip(
                        ui,
                        theme,
                        &format!("{:.2}×", self.vfx.speed),
                        (self.vfx.speed - 1.0).abs() > 0.01,
                    )
                    .on_hover_text("点击循环：0.25× / 0.5× / 1× / 2×")
                    .clicked()
                    {
                        self.vfx.speed = match self.vfx.speed {
                            s if s < 0.3 => 0.5,
                            s if s < 0.8 => 1.0,
                            s if s < 1.5 => 2.0,
                            _ => 0.25,
                        };
                    }
                    if w::chip(ui, theme, "循环", self.vfx.looping).clicked() {
                        self.vfx.looping = !self.vfx.looping;
                    }
                    ui.add_space(6.0);
                    let un = self.vfx.undo_len();
                    let rn = self.vfx.redo_len();
                    let undo_chip = w::chip(
                        ui,
                        theme,
                        &if un > 0 { format!("↶ 撤销 {un}") } else { "↶ 撤销".to_string() },
                        false,
                    )
                    .on_hover_text(match (un, self.vfx.undo_label()) {
                        (0, _) => "Ctrl+Z · 还没有可撤销的操作".to_string(),
                        (_, Some(l)) => format!("Ctrl+Z · 可撤销 {un} 步 · 上一步：{l}"),
                        (_, None) => format!("Ctrl+Z · 可撤销 {un} 步"),
                    });
                    let redo_chip = w::chip(
                        ui,
                        theme,
                        &if rn > 0 { format!("↷ 重做 {rn}") } else { "↷ 重做".to_string() },
                        false,
                    )
                    .on_hover_text(match (rn, self.vfx.redo_label()) {
                        (0, _) => "Ctrl+Shift+Z · 还没有可重做的操作".to_string(),
                        (_, Some(l)) => format!("Ctrl+Shift+Z · 可重做 {rn} 步 · 下一步：{l}"),
                        (_, None) => format!("Ctrl+Shift+Z · 可重做 {rn} 步"),
                    });
                    if undo_chip.clicked() {
                        let m = self.vfx.undo();
                        self.toast(m);
                    }
                    if redo_chip.clicked() {
                        let m = self.vfx.redo();
                        self.toast(m);
                    }
                    ui.add_space(8.0);
                    ui.separator();
                    let blade_chip = w::chip(ui, theme, "刀片 (B)", self.vfx.blade).on_hover_text(
                        "快捷键 B：打开后鼠标点片段任意位置就直接切开（不用先选片段、不用先对播放头）；\n再点一下或按 Esc 退出 · 也可按住 Alt 直接点片段切一刀",
                    );
                    let split = w::chip(ui, theme, "切开 (S)", false).on_hover_text(
                        "快捷键 S：把选中的图层在播放头切成两段\nShift+S：一刀切开播放头下的全部图层\n也可直接 Alt+点片段，或开「刀片」模式点哪切哪",
                    );
                    if blade_chip.clicked() {
                        self.vfx.blade = !self.vfx.blade;
                        let on = self.vfx.blade;
                        self.toast(if on {
                            "刀片模式：点片段任意位置就切开 · 再按 B 或 Esc 退出"
                        } else {
                            "已退出刀片模式"
                        });
                    }
                    let dup = w::chip(ui, theme, "复制", false)
                        .on_hover_text("把选中的图层片段复制到播放头");
                    let del = w::chip(ui, theme, "删除", false)
                        .on_hover_text("快捷键 Delete / Backspace：删除选中的图层片段");
                    let clear = w::chip(ui, theme, "清空", false)
                        .on_hover_text("清空整条时间线（可从左栏重新添加组件）");
                    if split.clicked() {
                        if let Err(e) = self.vfx.split_selected() {
                            self.toast(e);
                        }
                    }
                    if dup.clicked() {
                        match self.vfx.duplicate_selected() {
                            Ok(m) => self.toast(m),
                            Err(e) => self.toast(e),
                        }
                    }
                    if del.clicked() {
                        match self.vfx.delete_selected() {
                            Ok(m) => self.toast(m),
                            Err(e) => self.toast(e),
                        }
                    }
                    if clear.clicked() {
                        let n = self.vfx.clear_timeline();
                        self.toast(format!("已清空时间线 · {} 个组件", n));
                    }
                    if self.vfx.blade {
                        ui.label(
                            RichText::new("刀片：点片段即切开 · B / Esc 退出")
                                .size(10.5)
                                .color(theme.colors.accent),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        let zoom = self.vfx.tl_zoom;
                        let zoomed = zoom > 1.001;
                        if w::chip(ui, theme, "适应", !zoomed)
                            .on_hover_text("Ctrl+0 · 整条时长铺满时间线（1×）")
                            .clicked()
                        {
                            self.vfx.tl_zoom_fit();
                        }
                        if w::chip(ui, theme, "＋", false)
                            .on_hover_text("Ctrl+= · 放大时间线（锚点在播放头）")
                            .clicked()
                        {
                            self.vfx.tl_zoom_by(1.25, None);
                        }
                        if w::chip(ui, theme, "－", false)
                            .on_hover_text("Ctrl+- · 缩小时间线")
                            .clicked()
                        {
                            self.vfx.tl_zoom_by(0.8, None);
                        }
                        ui.label(
                            RichText::new(format!("{:.0}%", zoom * 100.0))
                                .monospace()
                                .size(11.0)
                                .color(if zoomed { theme.colors.accent } else { theme.colors.text_3 }),
                        );
                    });
                });
                ui.add_space(2.0);

                // 时间线缩放 / 平移：播放中播放头跑出可视区就自动翻页；其余时候夹回合法范围
                {
                    let dur0 = self.vfx.timeline_duration().max(0.01);
                    let span0 = self.vfx.tl_view_span();
                    if self.vfx.playing {
                        if self.vfx.time < self.vfx.tl_view
                            || self.vfx.time > self.vfx.tl_view + span0
                        {
                            self.vfx.tl_view = (self.vfx.time - span0 * 0.1)
                                .clamp(0.0, (dur0 - span0).max(0.0));
                        }
                    } else {
                        self.vfx.clamp_tl_view();
                    }
                }
                let area = ui.available_rect_before_wrap();
                let dur = self.vfx.timeline_duration().max(0.01);
                let span = self.vfx.tl_view_span();
                let view_start = self.vfx.tl_view;
                let g = tl_geom(area, dur, &self.vfx.clips, view_start, span);
                let p = ui.painter_at(area);
                let top = area.top() + 2.0;
                let rows_bottom = area.bottom() - 14.0;
                let bar = Rect::from_min_max(
                    egui::pos2(g.x0, area.bottom() - 12.0),
                    egui::pos2(g.x0 + g.ww, area.bottom() - 4.0),
                );

                // 刻度尺（步长随缩放自动选，保证相邻主刻度 ≥ 58px）
                let step = [0.05f32, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 30.0]
                    .iter()
                    .copied()
                    .find(|s| *s / span * g.ww >= 58.0)
                    .unwrap_or(60.0);
                let k0 = (view_start / step).floor() as i32;
                let mut k = k0;
                let mut last_label_x: Option<f32> = None;
                loop {
                    let tt = k as f32 * step;
                    if tt > view_start + span + 1e-4 || k - k0 > 400 {
                        break;
                    }
                    if tt >= view_start - 1e-4 {
                        let x = g.x0 + ((tt - view_start) / span) * g.ww;
                        let strong = k % 2 == 0;
                        p.vline(
                            x,
                            top + 12.0..=rows_bottom,
                            Stroke::new(
                                1.0_f32,
                                Color32::from_rgba_unmultiplied(
                                    255,
                                    255,
                                    255,
                                    if strong { 12 } else { 6 },
                                ),
                            ),
                        );
                        if strong {
                            last_label_x = Some(x);
                            p.text(
                                egui::pos2(x, top + 1.0),
                                Align2::CENTER_TOP,
                                if step < 0.1 {
                                    format!("{:.2}s", tt)
                                } else {
                                    format!("{:.1}s", tt)
                                },
                                FontId::proportional(10.0),
                                theme.colors.text_3,
                            );
                        }
                    }
                    k += 1;
                }
                // 第 70 轮：整条时间线都在视野内时，在最右端补一个总长刻度（避免最后一格停在 2.2s）
                if view_start <= 1e-3 && dur <= view_start + span + 0.02 {
                    let x_end = g.x0 + g.ww;
                    if last_label_x.map_or(true, |lx| x_end - lx > 44.0) {
                        p.vline(
                            x_end,
                            top + 12.0..=rows_bottom,
                            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 16)),
                        );
                        p.text(
                            egui::pos2(x_end - 1.0, top + 1.0),
                            Align2::RIGHT_TOP,
                            format!("{:.2}s", dur),
                            FontId::proportional(10.0),
                            theme.colors.text_2,
                        );
                    }
                }

                // 第 40 轮：循环播放区间带（刻度下方一条强调色区间带 + 入 / 出点竖线标记）
                if let Some((a, b)) = self.vfx.loop_range() {
                    let xa = g.x0 + ((a - view_start) / span) * g.ww;
                    let xb = g.x0 + ((b - view_start) / span) * g.ww;
                    let right_lim = area.right() - 10.0;
                    if xb >= g.x0 && xa <= right_lim {
                        let va = xa.max(g.x0);
                        let vb = xb.min(right_lim);
                        let alpha_band = if self.vfx.loop_on { 54 } else { 26 };
                        let band = Rect::from_min_max(
                            egui::pos2(va, top + 13.5),
                            egui::pos2(vb, g.rows_top + 3.0),
                        );
                        p.rect_filled(
                            band,
                            CornerRadius::same(2),
                            Colors::alpha(theme.colors.accent, alpha_band),
                        );
                        p.rect_stroke(
                            band,
                            CornerRadius::same(2),
                            Stroke::new(
                                1.0_f32,
                                Colors::alpha(
                                    theme.colors.accent,
                                    if self.vfx.loop_on { 190 } else { 110 },
                                ),
                            ),
                            StrokeKind::Inside,
                        );
                        let mark = |x: f32, label: &str| {
                            if x >= g.x0 - 1.0 && x <= right_lim + 1.0 {
                                p.vline(
                                    x,
                                    top + 12.0..=rows_bottom,
                                    Stroke::new(1.0_f32, Colors::alpha(theme.colors.accent, 150)),
                                );
                                p.text(
                                    egui::pos2(x, g.rows_top + 8.0),
                                    Align2::CENTER_TOP,
                                    label,
                                    FontId::proportional(9.0),
                                    theme.colors.accent,
                                );
                            }
                        };
                        mark(xa, "入");
                        mark(xb, "出");
                        if vb - va > 86.0 {
                            p.text(
                                egui::pos2((va + vb) * 0.5, (top + 13.5 + g.rows_top + 3.0) * 0.5),
                                Align2::CENTER_CENTER,
                                format!(
                                    "区间 {:.2}–{:.2} s · {:.2} s{}",
                                    a,
                                    b,
                                    b - a,
                                    if self.vfx.loop_on { "" } else { " · 未开启" }
                                ),
                                FontId::proportional(9.5),
                                theme.colors.accent,
                            );
                        }
                    }
                }

                // 3 条类型轨道：底色带 + 轨道名 + 片段数
                p.vline(
                    g.x0,
                    top + 18.0..=rows_bottom,
                    Stroke::new(1.0_f32, theme.colors.line),
                );
                for ti in 0..paint::TRACK_NAMES.len() {
                    let y0 = g.rows_top + g.track_row0[ti] as f32 * g.row_h;
                    let lanes = g.track_lanes[ti] as f32;
                    let bh = (lanes * g.row_h).min(rows_bottom - y0);
                    if bh <= 1.0 {
                        continue;
                    }
                    let band = Rect::from_min_max(
                        egui::pos2(g.x0, y0),
                        egui::pos2(area.right() - 10.0, y0 + bh),
                    );
                    if ti % 2 == 0 {
                        p.rect_filled(band, CornerRadius::same(3), Color32::from_rgba_unmultiplied(255, 255, 255, 5));
                    }
                    p.hline(
                        g.x0..=area.right() - 10.0,
                        y0 + bh,
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 10)),
                    );
                    let n = self
                        .vfx
                        .clips
                        .iter()
                        .filter(|c| c.track() == ti)
                        .count();
                    let ly = y0 + (g.row_h * 0.5).min(bh * 0.5);
                    p.text(
                        egui::pos2(area.left() + 12.0, ly),
                        Align2::LEFT_CENTER,
                        paint::TRACK_NAMES[ti],
                        FontId::proportional(11.5),
                        if n > 0 { theme.colors.text_1 } else { theme.colors.text_3 },
                    );
                    if lanes * g.row_h >= 36.0 {
                        p.text(
                            egui::pos2(area.left() + 12.0, ly + 13.0),
                            Align2::LEFT_CENTER,
                            if n > 0 { format!("{n} 段") } else { "空".to_string() },
                            FontId::proportional(9.5),
                            theme.colors.text_3,
                        );
                    }
                }

                // 片段块（多选：选中的都亮边；主选中用主题强调色描边 + 裁剪手柄）
                let ptr_pos = ctx.input(|i| i.pointer.hover_pos());
                let alt_hold = ctx.input(|i| i.modifiers.alt);
                let space_down = ctx.input(|i| i.key_down(egui::Key::Space));
                // 第 55 轮：刀片模式 或 按住 Alt 时，悬停片段画一条虚线切口预览（x = 切口像素位置）
                let cut_hover_x: Option<f32> = if (self.vfx.blade || alt_hold)
                    && self.vfx.drag.is_none()
                    && self.vfx.tl_marquee.is_none()
                {
                    ptr_pos
                        .filter(|pp| {
                            pp.y >= g.rows_top
                                && pp.y <= rows_bottom
                                && g.clip_rects.iter().any(|(ci, r)| {
                                    r.contains(*pp)
                                        && self.vfx.clips.get(*ci).map_or(false, |c| !c.locked)
                                })
                        })
                        .map(|pp| pp.x.clamp(g.x0, g.x0 + g.ww))
                } else {
                    None
                };
                // 第 64 轮：普通模式下悬停片段也画一条浅色虚线 + 「双击切开」提示——不用切模式，双击哪就切哪。
                let dbl_hover_x: Option<f32> = if !self.vfx.blade
                    && !alt_hold
                    && !space_down
                    && self.vfx.drag.is_none()
                    && self.vfx.tl_marquee.is_none()
                {
                    ptr_pos
                        .filter(|pp| {
                            pp.y >= g.rows_top
                                && pp.y <= rows_bottom
                                && g.clip_rects.iter().any(|(ci, r)| {
                                    r.contains(*pp)
                                        && self.vfx.clips.get(*ci).map_or(false, |c| !c.locked)
                                })
                        })
                        .map(|pp| pp.x.clamp(g.x0, g.x0 + g.ww))
                } else {
                    None
                };
                let sel_list = self.vfx.selected_list();
                let multi = sel_list.len() > 1;
                // 片段只画在轨道区里（不压到左边的轨道名列 / 上方刻度尺 / 下方平移条）
                let rows_clip = Rect::from_min_max(
                    egui::pos2(g.x0 + 1.0, g.rows_top - 10.0),
                    egui::pos2(area.right(), rows_bottom),
                );
                for (i, r) in &g.clip_rects {
                    if r.right() < area.left() || r.left() > area.right() + 2.0 {
                        continue;
                    }
                    let Some(c) = self.vfx.clips.get(*i) else {
                        continue;
                    };
                    let vis = r.intersect(rows_clip);
                    if vis.width() < 1.0 {
                        continue;
                    }
                    // 缩放后片段比屏幕宽：可见段从轨道区左边开始 → 名字 / 勾 / 时长都钉在可见段里（粘性标签）
                    let sticky = r.left() < g.x0 - 0.5;
                    let lx = if sticky { vis.left() } else { r.left() };
                    let pc = p.with_clip_rect(rows_clip);
                    let gc = c.params.graded();
                    let col = Color32::from_rgb(gc[0], gc[1], gc[2]);
                    let sel = sel_list.contains(i);
                    let primary = self.vfx.selected_clip == Some(*i);
                    let hov = ptr_pos.map_or(false, |pp| {
                        pp.y >= g.rows_top && pp.y <= rows_bottom && r.contains(pp)
                    });
                    let fill = if primary {
                        Colors::alpha(col, 132)
                    } else if sel {
                        Colors::alpha(col, 104)
                    } else if hov {
                        Colors::alpha(col, 82)
                    } else {
                        Colors::alpha(col, 54)
                    };
                    // 第 40 轮：锁定的片段整体压暗，一眼能和可编辑片段区分开
                    let fill = if c.locked { Colors::alpha(col, 28) } else { fill };
                    pc.rect_filled(*r, CornerRadius::same(4), fill);
                    let strip =
                        Rect::from_min_max(r.min, egui::pos2(r.left() + 3.0, r.bottom()));
                    pc.rect_filled(strip, CornerRadius::same(2), col);
                    let (sw, sc) = if primary {
                        (1.8_f32, theme.colors.accent)
                    } else if sel {
                        (1.4_f32, Colors::alpha(theme.colors.accent, 190))
                    } else {
                        (1.0_f32, Colors::alpha(col, 110))
                    };
                    pc.rect_stroke(*r, CornerRadius::same(4), Stroke::new(sw, sc), StrokeKind::Inside);
                    // 第 33 轮：淡入 / 淡出 —— 片段两端画渐变楔形（越靠边越暗），斜线标出淡入淡出终点
                    // 第 38 轮：楔形边界按淡入淡出曲线采样（条带填充 + 折线，S 形曲线也画得对）
                    let px_per_s = g.ww / span.max(1e-4);
                    let fi_dx = (c.fade_in.max(0.0) * px_per_s).min(r.width());
                    let fo_dx = (c.fade_out.max(0.0) * px_per_s).min(r.width());
                    let wedge_fill = Color32::from_rgba_unmultiplied(8, 6, 5, 104);
                    let wedge_line = Stroke::new(1.2_f32, Colors::alpha(theme.colors.accent, 200));
                    let rh = r.height();
                    let fcv = VfxClip::clamp_fade_curve(c.fade_curve);
                    if fi_dx > 1.0 {
                        let mut pts: Vec<egui::Pos2> = Vec::with_capacity(17);
                        let mut prev: Option<egui::Pos2> = None;
                        for k in 0..=16 {
                            let u = k as f32 / 16.0;
                            let wgt = paint::fade_curve_progress(fcv, u);
                            let p = egui::pos2(r.left() + fi_dx * u, r.bottom() - rh * wgt);
                            if let Some(q) = prev {
                                pc.add(egui::Shape::convex_polygon(
                                    vec![
                                        egui::pos2(q.x, r.top()),
                                        egui::pos2(p.x, r.top()),
                                        p,
                                        q,
                                    ],
                                    wedge_fill,
                                    Stroke::NONE,
                                ));
                            }
                            pts.push(p);
                            prev = Some(p);
                        }
                        pc.add(egui::Shape::line(pts, wedge_line));
                    }
                    if fo_dx > 1.0 {
                        let fcv_out = c.out_fade_curve();
                        let mut pts: Vec<egui::Pos2> = Vec::with_capacity(17);
                        let mut prev: Option<egui::Pos2> = None;
                        for k in 0..=16 {
                            let u = k as f32 / 16.0;
                            let wgt = 1.0 - paint::fade_curve_progress(fcv_out, u);
                            let p = egui::pos2(r.right() - fo_dx * (1.0 - u), r.bottom() - rh * wgt);
                            if let Some(q) = prev {
                                pc.add(egui::Shape::convex_polygon(
                                    vec![
                                        egui::pos2(q.x, r.top()),
                                        egui::pos2(p.x, r.top()),
                                        p,
                                        q,
                                    ],
                                    wedge_fill,
                                    Stroke::NONE,
                                ));
                            }
                            pts.push(p);
                            prev = Some(p);
                        }
                        pc.add(egui::Shape::line(pts, wedge_line));
                    }
                    if sel && multi && vis.width() > 26.0 {
                        let bx = egui::pos2(lx + 10.0, r.top() + 9.0);
                        pc.circle_filled(bx, 5.0, theme.colors.accent);
                        let tick = Stroke::new(1.5_f32, Color32::from_rgb(26, 15, 7));
                        pc.line_segment(
                            [
                                egui::pos2(bx.x - 2.4, bx.y + 0.2),
                                egui::pos2(bx.x - 0.6, bx.y + 2.0),
                            ],
                            tick,
                        );
                        pc.line_segment(
                            [
                                egui::pos2(bx.x - 0.6, bx.y + 2.0),
                                egui::pos2(bx.x + 2.6, bx.y - 2.0),
                            ],
                            tick,
                        );
                    }
                    let cp = pc.with_clip_rect(vis);
                    // 第 40 轮：锁定 / 打组角标（片段左上角小标签）
                    {
                        let mut tag_x = lx + 8.0;
                        let tag_y = r.top() + 9.0;
                        if c.locked && vis.width() > 34.0 && tag_x + 26.0 <= vis.right() - 2.0 {
                            let tr = Rect::from_min_size(
                                egui::pos2(tag_x, tag_y - 6.0),
                                egui::vec2(26.0, 12.0),
                            );
                            cp.rect_filled(
                                tr,
                                CornerRadius::same(3),
                                Color32::from_rgba_unmultiplied(24, 18, 12, 190),
                            );
                            cp.rect_stroke(
                                tr,
                                CornerRadius::same(3),
                                Stroke::new(1.0_f32, Colors::alpha(theme.colors.warn, 200)),
                                StrokeKind::Inside,
                            );
                            cp.text(
                                tr.center(),
                                Align2::CENTER_CENTER,
                                "锁定",
                                FontId::proportional(8.5),
                                theme.colors.warn,
                            );
                            tag_x += 30.0;
                        }
                        if c.group != 0 && vis.width() > 34.0 && tag_x + 26.0 <= vis.right() - 2.0 {
                            let gtxt = format!("组{}", c.group);
                            let tr = Rect::from_min_size(
                                egui::pos2(tag_x, tag_y - 6.0),
                                egui::vec2(26.0, 12.0),
                            );
                            cp.rect_filled(
                                tr,
                                CornerRadius::same(3),
                                Color32::from_rgba_unmultiplied(24, 18, 12, 190),
                            );
                            cp.rect_stroke(
                                tr,
                                CornerRadius::same(3),
                                Stroke::new(1.0_f32, Colors::alpha(theme.colors.accent, 200)),
                                StrokeKind::Inside,
                            );
                            cp.text(
                                tr.center(),
                                Align2::CENTER_CENTER,
                                gtxt,
                                FontId::proportional(8.5),
                                theme.colors.accent,
                            );
                        }
                    }
                    // 第 40 轮：参数关键帧菱形标记（青 强度 · 橙 大小 · 紫 色相 · 金 亮度），画在片段底部
                    if !c.keys.is_empty() && vis.width() > 14.0 {
                        let kd = c.dur.max(1e-4);
                        let ky = r.bottom() - 6.5;
                        for kf in &c.keys {
                            let kx = r.left() + (kf.t / kd).clamp(0.0, 1.0) * r.width();
                            if kx < vis.left() - 3.0 || kx > vis.right() + 3.0 {
                                continue;
                            }
                            let kc = match kf.prop {
                                0 => Color32::from_rgb(130, 230, 255),
                                1 => Color32::from_rgb(255, 170, 80),
                                2 => Color32::from_rgb(210, 140, 255),
                                _ => Color32::from_rgb(255, 230, 120),
                            };
                            let dia = vec![
                                egui::pos2(kx, ky - 3.6),
                                egui::pos2(kx + 3.6, ky),
                                egui::pos2(kx, ky + 3.6),
                                egui::pos2(kx - 3.6, ky),
                            ];
                            cp.add(egui::Shape::convex_polygon(
                                dia,
                                kc,
                                Stroke::new(1.0_f32, Color32::from_rgb(20, 12, 6)),
                            ));
                        }
                    }
                    // 第 54 轮：地面动效触发点 —— 片段底部绿色菱形 + 细竖线（主选中时更大，可直接拖动改延迟）
                    if c.params.floor_fx & 3 != 0 && vis.width() > 14.0 {
                        let gd = c.dur.max(1e-4);
                        let gx = r.left() + (floor_marker_local(c) / gd).clamp(0.0, 1.0) * r.width();
                        if gx >= vis.left() - 4.0 && gx <= vis.right() + 4.0 {
                            let gy = r.bottom() - 6.5;
                            let gcol = Color32::from_rgb(110, 245, 150);
                            cp.vline(
                                gx,
                                r.top() + 4.0..=(gy - 3.5),
                                Stroke::new(
                                    if primary { 1.6_f32 } else { 1.0_f32 },
                                    Colors::alpha(gcol, if primary { 210 } else { 105 }),
                                ),
                            );
                            let sz = if primary { 4.8 } else { 3.6 };
                            let dia = vec![
                                egui::pos2(gx, gy - sz),
                                egui::pos2(gx + sz, gy),
                                egui::pos2(gx, gy + sz),
                                egui::pos2(gx - sz, gy),
                            ];
                            cp.add(egui::Shape::convex_polygon(
                                dia,
                                if primary { gcol } else { Colors::alpha(gcol, 190) },
                                Stroke::new(1.0_f32, Color32::from_rgb(12, 24, 16)),
                            ));
                        }
                    }
                    if vis.width() > 26.0 {
                        let tag_w = (if c.locked { 30.0 } else { 0.0 })
                            + (if c.group != 0 { 30.0 } else { 0.0 });
                        let name_rect = cp.text(
                            egui::pos2(lx + if sel && multi { 19.0 } else { 8.0 } + tag_w, r.center().y),
                            Align2::LEFT_CENTER,
                            c.layer_name(self.vfx.name_en),
                            FontId::proportional(10.5),
                            if hov || sel {
                                Color32::from_rgb(248, 244, 238)
                            } else {
                                theme.colors.text_1
                            },
                        );
                        // 第 34 轮：片段速度角标 —— 速度 ≠ 1× 时在片段名右侧画「2.00×」小药丸（时长文字左边留空，放不下就不画）
                        // 第 36 轮：带曲线 / 倒放时药丸里追加「快 / 慢 / 缓 / 倒」（如「1.50× 快·倒」），药丸跟着加宽
                        // 第 70 轮：内容拆分过的片段再追加「裁·右半」药丸，一眼看出哪段被切过
                        let mut badge_right = name_rect.right();
                        let sp = VfxClip::clamp_speed(c.speed);
                        let mut extra = String::new();
                        match c.curve {
                            1 => extra.push('快'),
                            2 => extra.push('慢'),
                            3 => extra.push('缓'),
                            _ => {}
                        }
                        if c.reverse {
                            if !extra.is_empty() {
                                extra.push('·');
                            }
                            extra.push('倒');
                        }
                        if (sp - 1.0).abs() > 1e-4 || !extra.is_empty() {
                            let badge_txt = if extra.is_empty() {
                                format!("{:.2}×", sp)
                            } else {
                                format!("{:.2}× {}", sp, extra)
                            };
                            let bw = 40.0 + if extra.is_empty() {
                                0.0
                            } else {
                                10.5 * (extra.chars().count() as f32 + 1.0)
                            };
                            let br = egui::Rect::from_min_size(
                                egui::pos2(name_rect.right() + 6.0, r.center().y - 7.5),
                                egui::vec2(bw, 15.0),
                            );
                            let right_limit = if vis.width() > 122.0 && r.right() <= vis.right() + 0.5 {
                                vis.right() - 40.0
                            } else {
                                vis.right() - 2.0
                            };
                            if br.left() >= vis.left() + 2.0 && br.right() <= right_limit {
                                cp.rect_filled(
                                    br,
                                    CornerRadius::same(4),
                                    Colors::alpha(theme.colors.accent, 54),
                                );
                                cp.rect_stroke(
                                    br,
                                    CornerRadius::same(4),
                                    Stroke::new(1.0_f32, Colors::alpha(theme.colors.accent, 170)),
                                    StrokeKind::Inside,
                                );
                                cp.text(
                                    br.center(),
                                    Align2::CENTER_CENTER,
                                    badge_txt,
                                    FontId::proportional(9.5),
                                    Color32::from_rgb(255, 226, 170),
                                );
                                badge_right = br.right();
                            }
                        }
                        if !crate::vfx_render::uv_crop_is_full(c.params.uv_crop) {
                            let crop_txt = format!("裁·{}", VfxState::crop_label(c.params.uv_crop));
                            let cw = 18.0 + 10.5 * crop_txt.chars().count() as f32;
                            let br = egui::Rect::from_min_size(
                                egui::pos2(badge_right + 6.0, r.center().y - 7.5),
                                egui::vec2(cw, 15.0),
                            );
                            let right_limit = if vis.width() > 122.0 && r.right() <= vis.right() + 0.5 {
                                vis.right() - 40.0
                            } else {
                                vis.right() - 2.0
                            };
                            if br.left() >= vis.left() + 2.0 && br.right() <= right_limit {
                                cp.rect_filled(
                                    br,
                                    CornerRadius::same(4),
                                    Colors::alpha(theme.colors.warn, 42),
                                );
                                cp.rect_stroke(
                                    br,
                                    CornerRadius::same(4),
                                    Stroke::new(1.0_f32, Colors::alpha(theme.colors.warn, 175)),
                                    StrokeKind::Inside,
                                );
                                cp.text(
                                    br.center(),
                                    Align2::CENTER_CENTER,
                                    crop_txt,
                                    FontId::proportional(9.5),
                                    Color32::from_rgb(255, 214, 140),
                                );
                            }
                        }
                    }
                    if vis.width() > 122.0 && r.right() <= vis.right() + 0.5 {
                        cp.text(
                            egui::pos2(vis.right() - 6.0, r.center().y),
                            Align2::RIGHT_CENTER,
                            format!("{:.2}s", c.dur),
                            FontId::proportional(9.5),
                            theme.colors.text_3,
                        );
                    }
                    // 裁剪手柄（主选中或悬停时显示；裁剪只改主选中的这一条）
                    if primary || hov {
                        let hy0 = r.top() + 4.0;
                        let hy1 = r.bottom() - 4.0;
                        pc.vline(
                            r.left() + 2.5,
                            hy0..=hy1,
                            Stroke::new(2.0_f32, Colors::alpha(theme.colors.accent, 170)),
                        );
                        pc.vline(
                            r.right() - 2.5,
                            hy0..=hy1,
                            Stroke::new(2.0_f32, Colors::alpha(theme.colors.accent, 170)),
                        );
                    }
                    // 淡入 / 淡出圆手柄（主选中时画在片段顶部：淡入终点 / 淡出起点，拖它改时长）
                    if primary {
                        let hy = r.top() + 7.0;
                        let hx0 = r.left() + fi_dx;
                        let hx1 = r.right() - fo_dx;
                        let ring = Color32::from_rgb(34, 20, 9);
                        let core = Color32::from_rgb(255, 226, 170);
                        for hx in [hx0, hx1] {
                            let hp = egui::pos2(hx, hy);
                            pc.circle_filled(hp, 4.4, ring);
                            pc.circle_filled(hp, 3.1, core);
                        }
                    }
                }

                // 第 55 轮：刀片 / Alt 悬停切口预览（贯穿轨道区的虚线 + 顶部时间标签）
                if let Some(cx) = cut_hover_x {
                    let cut_t = (((cx - g.x0) / g.ww).clamp(0.0, 1.0) * span + view_start)
                        .clamp(0.0, dur);
                    let col = if self.vfx.blade {
                        Color32::from_rgb(130, 235, 255)
                    } else {
                        theme.colors.accent
                    };
                    let mut dy = top + 11.0;
                    while dy < rows_bottom {
                        let dy2 = (dy + 6.0).min(rows_bottom);
                        p.vline(cx, dy..=dy2, Stroke::new(1.6_f32, col));
                        dy += 11.0;
                    }
                    let txt = format!("{:.2}s 切开", cut_t);
                    let tw = 70.0;
                    let lx = if cx + tw + 8.0 > area.right() - 10.0 {
                        cx - tw - 6.0
                    } else {
                        cx + 6.0
                    };
                    let lr = Rect::from_min_size(
                        egui::pos2(lx, g.rows_top - 15.0),
                        egui::vec2(tw, 14.0),
                    );
                    p.rect_filled(
                        lr,
                        CornerRadius::same(3),
                        Color32::from_rgba_unmultiplied(16, 20, 24, 235),
                    );
                    p.rect_stroke(
                        lr,
                        CornerRadius::same(3),
                        Stroke::new(1.0_f32, col),
                        StrokeKind::Inside,
                    );
                    p.text(
                        lr.center(),
                        Align2::CENTER_CENTER,
                        txt,
                        FontId::proportional(9.5),
                        col,
                    );
                }

                // 第 64 轮：普通模式悬停切口的浅色预览（虚线 + 提示「双击切开」）
                if let Some(cx) = dbl_hover_x {
                    let cut_t = (((cx - g.x0) / g.ww).clamp(0.0, 1.0) * span + view_start)
                        .clamp(0.0, dur);
                    let col = Colors::alpha(theme.colors.accent, 165);
                    let mut dy = top + 11.0;
                    while dy < rows_bottom {
                        let dy2 = (dy + 4.0).min(rows_bottom);
                        p.vline(cx, dy..=dy2, Stroke::new(1.2_f32, col));
                        dy += 9.0;
                    }
                    let txt = format!("双击切开 {:.2}s", cut_t);
                    let tw = 86.0;
                    let lx = if cx + tw + 8.0 > area.right() - 10.0 {
                        cx - tw - 6.0
                    } else {
                        cx + 6.0
                    };
                    let lr = Rect::from_min_size(
                        egui::pos2(lx, g.rows_top - 15.0),
                        egui::vec2(tw, 14.0),
                    );
                    p.rect_filled(
                        lr,
                        CornerRadius::same(3),
                        Color32::from_rgba_unmultiplied(16, 20, 24, 225),
                    );
                    p.rect_stroke(
                        lr,
                        CornerRadius::same(3),
                        Stroke::new(1.0_f32, col),
                        StrokeKind::Inside,
                    );
                    p.text(
                        lr.center(),
                        Align2::CENTER_CENTER,
                        txt,
                        FontId::proportional(9.5),
                        Colors::alpha(theme.colors.accent, 235),
                    );
                }

                if self.vfx.clips.is_empty() {
                    p.text(
                        egui::pos2(
                            (g.x0 + area.right() - 10.0) * 0.5,
                            (g.rows_top + rows_bottom) * 0.5,
                        ),
                        Align2::CENTER_CENTER,
                        "时间线为空 · 从左栏「单个组件」点一个加到播放头",
                        FontId::proportional(12.0),
                        theme.colors.text_3,
                    );
                }

                // 播放头（不在可视区时不画，顶部刻度上也不会有它的圆点）
                let in_view = self.vfx.time >= view_start - 1e-4 && self.vfx.time <= view_start + span + 1e-4;
                if in_view {
                    let px = g.x0 + ((self.vfx.time - view_start) / span) * g.ww;
                    p.vline(px, top..=rows_bottom, Stroke::new(1.5_f32, theme.colors.accent));
                    p.circle_filled(egui::pos2(px, top + 1.0), 4.0, theme.colors.accent);
                }

                // 拖动吸附时的对齐参考线
                if let Some(st) = self.vfx.tl_snap_at {
                    let sx = g.x0 + ((st - view_start) / span) * g.ww;
                    if sx >= g.x0 - 1.0 && sx <= g.x0 + g.ww + 1.0 {
                        let snap_col = Color32::from_rgb(255, 214, 120);
                        p.vline(sx, top + 10.0..=rows_bottom, Stroke::new(1.5_f32, snap_col));
                        let at_right = sx > g.x0 + g.ww * 0.7;
                        p.text(
                            egui::pos2(sx + if at_right { -4.0 } else { 4.0 }, top + 1.0),
                            if at_right { Align2::RIGHT_TOP } else { Align2::LEFT_TOP },
                            format!("对齐 {:.2}s", st),
                            FontId::proportional(10.0),
                            snap_col,
                        );
                    }
                }

                // 框选矩形
                if let Some((a, b)) = self.vfx.tl_marquee {
                    let mr = Rect::from_two_pos(a, b);
                    p.rect_filled(mr, CornerRadius::same(2), Colors::alpha(theme.colors.accent, 28));
                    p.rect_stroke(
                        mr,
                        CornerRadius::same(2),
                        Stroke::new(1.0_f32, Colors::alpha(theme.colors.accent, 170)),
                        StrokeKind::Inside,
                    );
                }

                // 底部平移条：缩放后显示可视窗口的位置 / 宽度；拖动滑块或点空白都能挪可视区
                let zoom_now = (dur / span).max(1.0);
                let bar_tw = (bar.width() / zoom_now).max(24.0);
                let bar_tx = bar.left()
                    + ((view_start / dur).clamp(0.0, 1.0)) * (bar.width() - bar_tw).max(0.0);
                p.rect_filled(
                    bar,
                    CornerRadius::same(3),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 12),
                );
                let thumb = Rect::from_min_size(
                    egui::pos2(bar_tx, bar.top()),
                    egui::vec2(bar_tw, bar.height()),
                );
                p.rect_filled(
                    thumb,
                    CornerRadius::same(3),
                    if zoom_now > 1.001 {
                        Colors::alpha(theme.colors.accent, 150)
                    } else {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 26)
                    },
                );
                p.text(
                    egui::pos2(area.left() + 12.0, bar.center().y),
                    Align2::LEFT_CENTER,
                    if zoom_now > 1.001 {
                        format!("{:.1}–{:.1}s", view_start, view_start + span)
                    } else {
                        format!("全长 {:.1}s", dur)
                    },
                    FontId::proportional(9.5),
                    theme.colors.text_3,
                );

                // 交互：拖片段移动 / 拖边缘裁剪 / 拖刻度尺 scrub / 拖空白或 Ctrl+拖 框选 /
                //       Ctrl+点 多选 / 滚轮平移 / Ctrl+滚轮缩放 / 拖平移条 / 右键片段菜单
                let hit = Rect::from_min_max(
                    egui::pos2(area.left(), top),
                    egui::pos2(area.right(), area.bottom()),
                );
                let resp = ui.interact(hit, ui.id().with("vfx_tl"), Sense::click_and_drag());
                let ptr_t = |x: f32| {
                    (((x - g.x0) / g.ww).clamp(0.0, 1.0) * span + view_start).clamp(0.0, dur)
                };
                // 第 33 轮：主选中片段顶部的淡入 / 淡出圆手柄（拖它改淡入 / 淡出时长）
                let fade_handles: Vec<(usize, egui::Pos2, egui::Pos2)> = {
                    let px_per_s = g.ww / span.max(1e-4);
                    match self.vfx.selected_clip {
                        Some(pi) => g
                            .clip_rects
                            .iter()
                            .find(|(k, _)| *k == pi)
                            .and_then(|(_, r)| {
                                self.vfx.clips.get(pi).map(|c| {
                                    let hy = r.top() + 7.0;
                                    (
                                        pi,
                                        egui::pos2(r.left() + c.fade_in.max(0.0) * px_per_s, hy),
                                        egui::pos2(r.right() - c.fade_out.max(0.0) * px_per_s, hy),
                                    )
                                })
                            })
                            .into_iter()
                            .collect(),
                        None => Vec::new(),
                    }
                };
                // 第 54 轮：主选中片段底部的地面延迟菱形手柄（拖动改 floor_delay）
                let floor_handle: Option<(usize, egui::Pos2)> = {
                    match self.vfx.selected_clip {
                        Some(pi) => g
                            .clip_rects
                            .iter()
                            .find(|(k, _)| *k == pi)
                            .and_then(|(_, r)| {
                                self.vfx.clips.get(pi).filter(|c| c.params.floor_fx & 3 != 0).map(|c| {
                                    let gx = r.left()
                                        + (floor_marker_local(c) / c.dur.max(1e-4)).clamp(0.0, 1.0) * r.width();
                                    (pi, egui::pos2(gx, r.bottom() - 6.5))
                                })
                            }),
                        None => None,
                    }
                };
                let clip_at = |pos: egui::Pos2| -> Option<(usize, u8)> {
                    if pos.y < g.rows_top || pos.y > rows_bottom {
                        return None;
                    }
                    if let Some((ci, fp)) = floor_handle {
                        if (pos.x - fp.x).abs() <= 7.0 && (pos.y - fp.y).abs() <= 8.0 {
                            return Some((ci, 5));
                        }
                    }
                    for (ci, fi_p, fo_p) in &fade_handles {
                        if (pos.y - fi_p.y).abs() <= 8.0 {
                            if (pos.x - fi_p.x).abs() <= 7.0 {
                                return Some((*ci, 3));
                            }
                            if (pos.x - fo_p.x).abs() <= 7.0 {
                                return Some((*ci, 4));
                            }
                        }
                    }
                    for (i, r) in &g.clip_rects {
                        if r.contains(pos) {
                            let mode = if (pos.x - r.left()).abs() <= 5.0 {
                                1
                            } else if (r.right() - pos.x).abs() <= 5.0 {
                                2
                            } else {
                                0
                            };
                            return Some((*i, mode));
                        }
                    }
                    None
                };
                let cmd_down = ctx.input(|i| i.modifiers.command);
                // 滚轮：Ctrl+滚轮 = 以指针为锚缩放；普通滚轮 = 平移（横滚优先）
                if resp.hovered() {
                    // egui 会把 Ctrl+滚轮 折成 zoom_delta（此时 scroll 为 0），两种都给时间线缩放置换；普通滚轮才是平移
                    let (scroll, zoom_mod, zd) = ctx.input(|i| {
                        (
                            i.smooth_scroll_delta,
                            i.modifiers.command || i.modifiers.ctrl,
                            i.zoom_delta(),
                        )
                    });
                    let zoom_k = (scroll.y * 0.0038).exp() * zd;
                    if zoom_mod && (scroll.y.abs() > 0.01 || (zoom_k - 1.0).abs() > 1e-4) {
                        if let Some(hp) = resp.hover_pos() {
                            let a = ((hp.x - g.x0) / g.ww).clamp(0.0, 1.0);
                            self.vfx.tl_zoom_by(zoom_k, Some(a));
                        }
                    } else if !zoom_mod {
                        let d = if scroll.x.abs() > scroll.y.abs() {
                            scroll.x
                        } else {
                            scroll.y
                        };
                        if d.abs() > 0.01 {
                            let sp = self.vfx.tl_view_span();
                            let du = self.vfx.timeline_duration().max(0.01);
                            self.vfx.tl_view = (self.vfx.tl_view - d * sp * 0.0028)
                                .clamp(0.0, (du - sp).max(0.0));
                        }
                    }
                }
                if let Some(hp) = resp.hover_pos() {
                    if space_down && hp.y >= g.rows_top && hp.y <= rows_bottom {
                        // 空格按住：左右滑动拖播放头
                        ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    } else if hp.y >= g.rows_top && hp.y <= rows_bottom {
                        if let Some((_, mode)) = clip_at(hp) {
                            ctx.set_cursor_icon(if self.vfx.blade || alt_hold {
                                egui::CursorIcon::Crosshair
                            } else if mode == 0 {
                                egui::CursorIcon::Grab
                            } else {
                                egui::CursorIcon::ResizeHorizontal
                            });
                        } else if self.vfx.blade || zoom_now > 1.001 {
                            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                        }
                    } else if hp.y >= bar.top() && zoom_now > 1.001 {
                        ctx.set_cursor_icon(egui::CursorIcon::Grab);
                    }
                }
                if resp.drag_started() {
                    if space_down {
                        // 第 64 轮：按住空格 + 鼠标左右滑 = 前后拖播放头（老K式；不用去点顶部刻度）
                        self.vfx.space_used = true;
                        self.vfx.scrubbing = true;
                        self.vfx.drag = None;
                        self.vfx.drag_before = None;
                        self.vfx.drag_group.clear();
                        self.vfx.tl_marquee = None;
                        self.vfx.tl_pan_grab = None;
                        if let Some(pos) = ctx
                            .input(|i| i.pointer.press_origin())
                            .or_else(|| resp.interact_pointer_pos())
                        {
                            self.vfx.time = ptr_t(pos.x);
                        }
                    } else if self.vfx.blade {
                        // 刀片模式：不拖片段 / 不框选 / 不挪播放头，等单击直接切开
                    } else {
                    // 用按下瞬间的位置判定点在哪（拖出 6px 阈值后才触发 drag_started，那时再判会错过 5px 的裁剪手柄）
                    let origin = ctx
                        .input(|i| i.pointer.press_origin())
                        .or_else(|| resp.interact_pointer_pos());
                    if let Some(pos) = origin {
                        self.vfx.tl_snap_at = None;
                        if pos.y < g.rows_top {
                            self.vfx.scrubbing = true;
                            self.vfx.drag = None;
                            self.vfx.drag_before = None;
                            self.vfx.drag_group.clear();
                            self.vfx.tl_marquee = None;
                            self.vfx.tl_pan_grab = None;
                            self.vfx.time = ptr_t(pos.x);
                        } else if pos.y >= bar.top() - 1.0 {
                            // 抓平移条：点在滑块里就按抓点拖；点在滑块外先把滑块挪过去再接着拖
                            self.vfx.scrubbing = false;
                            self.vfx.drag = None;
                            self.vfx.drag_before = None;
                            self.vfx.drag_group.clear();
                            self.vfx.tl_marquee = None;
                            if zoom_now > 1.001 {
                                let inside = pos.x >= bar_tx && pos.x <= bar_tx + bar_tw;
                                let grab = if inside { pos.x - bar_tx } else { bar_tw * 0.5 };
                                if !inside {
                                    let nx = (pos.x - grab - bar.left())
                                        .clamp(0.0, (bar.width() - bar_tw).max(0.0));
                                    self.vfx.tl_view = (nx / (bar.width() - bar_tw).max(1.0))
                                        * (dur - span).max(0.0);
                                }
                                self.vfx.clamp_tl_view();
                                self.vfx.tl_pan_grab = Some(grab);
                            }
                        } else if cmd_down {
                            // Ctrl+拖动 = 框选（不挪片段）
                            self.vfx.drag = None;
                            self.vfx.drag_before = None;
                            self.vfx.scrubbing = false;
                            self.vfx.tl_pan_grab = None;
                            self.vfx.tl_marquee = Some((pos, pos));
                        } else if let Some((i, mode)) = clip_at(pos) {
                            self.vfx.scrubbing = false;
                            self.vfx.tl_pan_grab = None;
                            self.vfx.tl_marquee = None;
                            let was_selected = self.vfx.selected_list().contains(&i);
                            if !was_selected || mode != 0 {
                                self.vfx.select_only(i);
                            } else {
                                // 多选里拖动其中一条：整组一起走，被拖的这条当吸附参照
                                self.vfx.selected_clip = Some(i);
                            }
                            if let Some(c) = self.vfx.clips.get(i) {
                                let before = self.vfx.undo_snapshot(match mode {
                                    0 => "拖动片段",
                                    1 | 2 => "裁剪片段",
                                    5 => "调地面延迟",
                                    _ => "调淡入淡出",
                                });
                                if c.locked {
                                    // 第 40 轮：锁定的片段不能拖 / 裁 / 调淡入淡出
                                    self.toast(format!(
                                        "「{}」已锁定 · 右键选「解锁」后才能{}",
                                        c.layer_name(self.vfx.name_en),
                                        match mode {
                                            0 => "移动",
                                            1 | 2 => "裁剪",
                                            5 => "调地面延迟",
                                            _ => "调淡入淡出",
                                        }
                                    ));
                                    self.vfx.drag = None;
                                    self.vfx.drag_before = None;
                                    self.vfx.drag_group.clear();
                                } else {
                                    let clip = ClipDrag {
                                        clip: i,
                                        mode,
                                        x_press: pos.x,
                                        sec_per_px: span / g.ww.max(1.0),
                                        start: c.start,
                                        dur: c.dur,
                                        offset: c.offset,
                                        fade_in: c.fade_in,
                                        fade_out: c.fade_out,
                                        floor_local: floor_marker_local(c),
                                    };
                                    self.vfx.drag = Some(clip);
                                    self.vfx.drag_before = Some(before);
                                    if mode == 0 {
                                        // 第 40 轮：拖动同组任意一段 → 整组一起走（锁定的成员不动）
                                        let mut grp = self.vfx.selected_list();
                                        if c.group != 0 {
                                            for (k, cc) in self.vfx.clips.iter().enumerate() {
                                                if cc.group == c.group && !grp.contains(&k) {
                                                    grp.push(k);
                                                }
                                            }
                                        }
                                        self.vfx.drag_group = grp
                                            .into_iter()
                                            .filter_map(|k| {
                                                self.vfx
                                                    .clips
                                                    .get(k)
                                                    .filter(|cc| !cc.locked)
                                                    .map(|cc| (k, cc.start, cc.dur))
                                            })
                                            .collect();
                                    } else {
                                        self.vfx.drag_group = vec![(i, c.start, c.dur)];
                                    }
                                }
                            }
                        } else {
                            // 空白处拖动 = 框选
                            self.vfx.drag = None;
                            self.vfx.drag_before = None;
                            self.vfx.scrubbing = false;
                            self.vfx.tl_pan_grab = None;
                            self.vfx.tl_marquee = Some((pos, pos));
                        }
                    }
                    }
                }
                if resp.dragged() {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        if self.vfx.scrubbing {
                            self.vfx.time = ptr_t(pos.x);
                        } else if self.vfx.tl_pan_grab.is_some() {
                            if zoom_now > 1.001 {
                                let grab = self.vfx.tl_pan_grab.unwrap_or(0.0);
                                let nx = (pos.x - grab - bar.left())
                                    .clamp(0.0, (bar.width() - bar_tw).max(0.0));
                                self.vfx.tl_view = (nx / (bar.width() - bar_tw).max(1.0))
                                    * (dur - span).max(0.0);
                                self.vfx.clamp_tl_view();
                            }
                        } else if let Some((a, _)) = self.vfx.tl_marquee {
                            self.vfx.tl_marquee = Some((a, pos));
                        } else if let Some(d) = self.vfx.drag {
                            let dt_raw = (pos.x - d.x_press) * d.sec_per_px;
                            let thresh = 7.0 * d.sec_per_px;
                            let v = &mut self.vfx;
                            match d.mode {
                                0 => {
                                    let (dt, snap) = snap_group_dt(
                                        &v.clips,
                                        &v.drag_group,
                                        (d.start, d.dur),
                                        dt_raw,
                                        v.time,
                                        thresh,
                                    );
                                    v.tl_snap_at = snap;
                                    apply_group_dt(&mut v.clips, &v.drag_group, dt, (dur - 0.05).max(0.0));
                                }
                                1 => {
                                    let want = (d.start + dt_raw).clamp(0.0, d.start + d.dur - 0.15);
                                    let (ns, snap) = snap_edge_t(&v.clips, d.clip, want, v.time, thresh);
                                    let ns = ns.clamp(0.0, d.start + d.dur - 0.15);
                                    v.tl_snap_at = snap;
                                    if let Some(c) = v.clips.get_mut(d.clip) {
                                        let delta = ns - d.start;
                                        c.start = ns;
                                        c.dur = (d.dur - delta).max(0.12);
                                        // 第 34 轮：裁掉片头 → 偏移按 速度 前进，接得上特效动画
                                        // 第 36 轮：带速度曲线时按 F(delta/原时长) 算；倒放片段不挪偏移（只缩短时长）
                                        let sp = VfxClip::clamp_speed(c.speed);
                                        if !c.reverse {
                                            let adv = if delta >= 0.0 {
                                                paint::curve_progress(
                                                    c.curve,
                                                    if d.dur > 1e-4 { delta / d.dur } else { 0.0 },
                                                ) * sp
                                                    * d.dur
                                            } else {
                                                delta * sp
                                            };
                                            c.offset = (d.offset + adv).max(0.0);
                                        }
                                        // 第 33 轮：裁剪后淡入淡出夹进新时长
                                        let (fi, fo) = VfxClip::clamp_fades(c.fade_in, c.fade_out, c.dur);
                                        c.fade_in = fi;
                                        c.fade_out = fo;
                                    }
                                }
                                2 => {
                                    let want = (d.start + d.dur + dt_raw)
                                        .clamp(d.start + 0.12, d.start + 30.0);
                                    let (ne, snap) = snap_edge_t(&v.clips, d.clip, want, v.time, thresh);
                                    let ne = ne.clamp(d.start + 0.12, d.start + 30.0);
                                    v.tl_snap_at = snap;
                                    if let Some(c) = v.clips.get_mut(d.clip) {
                                        c.dur = snap_t(ne - d.start).max(0.12);
                                        let (fi, fo) = VfxClip::clamp_fades(c.fade_in, c.fade_out, c.dur);
                                        c.fade_in = fi;
                                        c.fade_out = fo;
                                    }
                                }
                                3 => {
                                    // 淡入手柄：往右拖加长（不能吃掉淡出）
                                    v.tl_snap_at = None;
                                    let max_in = (d.dur - d.fade_out).max(0.0);
                                    let want = ((d.fade_in + dt_raw).clamp(0.0, max_in) * 100.0).round() / 100.0;
                                    if let Some(c) = v.clips.get_mut(d.clip) {
                                        let (fi, fo) = VfxClip::clamp_fades(want, d.fade_out, d.dur);
                                        c.fade_in = fi;
                                        c.fade_out = fo;
                                    }
                                }
                                4 => {
                                    // 淡出手柄：往左拖加长（不能吃掉淡入）
                                    v.tl_snap_at = None;
                                    let max_out = (d.dur - d.fade_in).max(0.0);
                                    let want = ((d.fade_out - dt_raw).clamp(0.0, max_out) * 100.0).round() / 100.0;
                                    if let Some(c) = v.clips.get_mut(d.clip) {
                                        let (fi, fo) = VfxClip::clamp_fades(d.fade_in, want, d.dur);
                                        c.fade_in = fi;
                                        c.fade_out = fo;
                                    }
                                }
                                _ => {
                                    // 地面延迟手柄：按指针在片段内的本地时间反算特效时间轴上的延迟
                                    v.tl_snap_at = None;
                                    let want = (d.floor_local + dt_raw).clamp(0.0, d.dur.max(0.0));
                                    let mut nd = None;
                                    if let Some(c) = v.clips.get_mut(d.clip) {
                                        let v2 = floor_delay_at_local(c, want);
                                        c.params.floor_delay = v2;
                                        nd = Some(v2);
                                    }
                                    if let Some(v2) = nd {
                                        if v.selected_clip == Some(d.clip) {
                                            v.floor_delay = v2;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if resp.drag_stopped() {
                    let snap = self.vfx.tl_snap_at.take();
                    let fade_drag_clip = self.vfx.drag.filter(|d| d.mode == 3 || d.mode == 4).map(|d| d.clip);
                    let floor_drag_clip = self.vfx.drag.filter(|d| d.mode == 5).map(|d| d.clip);
                    let fade_changed = fade_drag_clip.is_some()
                        && self
                            .vfx
                            .drag_before
                            .as_ref()
                            .map_or(false, |b| !clips_equal(&b.clips, &self.vfx.clips));
                    let floor_changed = floor_drag_clip.is_some()
                        && self
                            .vfx
                            .drag_before
                            .as_ref()
                            .map_or(false, |b| !clips_equal(&b.clips, &self.vfx.clips));
                    self.vfx.tl_pan_grab = None;
                    if let Some((a, b)) = self.vfx.tl_marquee.take() {
                        let mr = Rect::from_two_pos(a, b);
                        if mr.width() > 3.0 || mr.height() > 3.0 {
                            let idxs: Vec<usize> = g
                                .clip_rects
                                .iter()
                                .filter(|(_, cr)| cr.intersects(mr))
                                .map(|(i, _)| *i)
                                .collect();
                            let n = idxs.len();
                            if n > 0 {
                                self.vfx.select_many(idxs, None);
                                self.toast(format!("框选了 {n} 个片段 · Ctrl+点可增减 · 拖动一起移"));
                            } else {
                                self.vfx.clear_selection();
                            }
                        }
                    }
                    self.vfx.finish_drag();
                    if let Some(t) = snap {
                        self.toast(format!("已吸附对齐到 {:.2} s", t));
                    } else if fade_changed {
                        if let Some(ci) = fade_drag_clip {
                            let msg = self.vfx.fade_toast(ci);
                            if !msg.is_empty() {
                                self.toast(msg);
                            }
                        }
                    } else if let Some(ci) = floor_drag_clip {
                        if floor_changed {
                            if let Some(c) = self.vfx.clips.get(ci) {
                                self.toast(format!("地面动效延迟 {:.2} s", c.params.floor_delay));
                            }
                        }
                    }
                }
                if resp.clicked() {
                    if space_down {
                        if let Some(pos) = resp.interact_pointer_pos() {
                            self.vfx.time = ptr_t(pos.x);
                        }
                        self.vfx.space_used = true;
                    } else if let Some(pos) = resp.interact_pointer_pos() {
                        let cmd = ctx.input(|i| i.modifiers.command);
                        let alt = ctx.input(|i| i.modifiers.alt);
                        let hit_idx = if pos.y >= g.rows_top && pos.y <= rows_bottom {
                            g.clip_rects
                                .iter()
                                .find(|(_, r)| r.contains(pos))
                                .map(|(i, _)| *i)
                        } else {
                            None
                        };
                        if pos.y < g.rows_top {
                            self.vfx.time = ptr_t(pos.x);
                        } else if pos.y >= bar.top() - 1.0 {
                            if zoom_now > 1.001 {
                                let t = ptr_t(pos.x);
                                let sp = self.vfx.tl_view_span();
                                let du = self.vfx.timeline_duration().max(0.01);
                                self.vfx.tl_view = (t - sp * 0.5).clamp(0.0, (du - sp).max(0.0));
                            }
                        } else if let Some(i) = hit_idx {
                            // 第 55 轮：刀片模式 或 Alt+点击片段 = 直接在指针处切开（不用先选、不用对播放头）
                            if self.vfx.blade || (alt && !cmd) {
                                let t = ptr_t(pos.x);
                                match self.vfx.split_clip_at(i, t) {
                                    Ok(m) => self.toast(m),
                                    Err(e) => self.toast(e),
                                }
                            } else {
                                let cur = self.vfx.selected_list();
                                if cmd {
                                    if self.vfx.selected_list().len() > 1 && self.vfx.selected_list().contains(&i) && self.vfx.selected_clip == Some(i) {
                                        self.vfx.select_only(i);
                                    } else {
                                        self.vfx.toggle_select(i);
                                    }
                                } else {
                                    if cur.len() != 1 || cur.first() != Some(&i) {
                                        self.vfx.select_only(i);
                                    }
                                    // 点击片段的同时把播放头挪到点击位置：紧接着按 S 就能从这儿切开
                                    self.vfx.time = ptr_t(pos.x);
                                }
                            }
                        } else if !cmd && !self.vfx.blade {
                            self.vfx.clear_selection();
                        }
                    }
                }
                // 第 64 轮：普通模式双击片段 = 就地切开（不用先开刀片 / 不用按 S / 不用对播放头，切完自动选中右半段）
                if resp.double_clicked() && !self.vfx.blade && !alt_hold && !space_down {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        if pos.y >= g.rows_top && pos.y <= rows_bottom {
                            if let Some((i, mode)) = clip_at(pos) {
                                if mode == 0 {
                                    let t = ptr_t(pos.x);
                                    match self.vfx.split_clip_at(i, t) {
                                        Ok(m) => self.toast(m),
                                        Err(e) => self.toast(e),
                                    }
                                }
                            }
                        }
                    }
                }
                if resp.secondary_clicked() {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        if let Some((i, _)) = clip_at(pos) {
                            if !self.vfx.selected_list().contains(&i) {
                                self.vfx.select_only(i);
                            } else if self.vfx.selected_clip != Some(i) {
                                self.vfx.selected_clip = Some(i);
                            }
                            let click_t = ptr_t(pos.x);
                            let items = self.vfx.clip_menu_items_at(i, Some(click_t));
                            let title = self
                                .vfx
                                .clips
                                .get(i)
                                .map(|c| {
                                    let n = self.vfx.selected_list().len();
                                    if n > 1 {
                                        format!("组件 · {}（已选 {} 个）", c.layer_name(self.vfx.name_en), n)
                                    } else {
                                        format!("组件 · {}", c.layer_name(self.vfx.name_en))
                                    }
                                })
                                .unwrap_or_else(|| "组件".into());
                            self.ctx_menu.open_at(pos, title, items);
                        }
                    }
                }
            });
    }

    // ── 左：特效库（最左竖排分类标签 + 组件库 / 总特效）──────────
    fn vfx_left_panel(&mut self, ctx: &egui::Context, theme: &Theme) {
        let mut click_effect: Option<usize> = None;
        let mut fav_click: Option<usize> = None;
        let mut add_comp: Option<(usize, usize)> = None;
        let mut ctx_effect: Option<(usize, egui::Pos2)> = None;
        let mut ctx_comp: Option<(usize, usize, egui::Pos2)> = None;
        egui::SidePanel::left("vfx_library")
            .resizable(true)
            .default_width(284.0)
            .width_range(240.0..=420.0)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                w::paint_panel_bg(ui, theme);
                ui.painter().vline(
                    full.right() - 0.5,
                    full.y_range(),
                    Stroke::new(1.0_f32, theme.colors.line),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("特效库")
                            .size(13.0)
                            .strong()
                            .color(theme.colors.text_1),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(10.0);
                        if w::chip(ui, theme, "整套特效", self.vfx.lib_tab == 1)
                            .on_hover_text("打开一整套特效：时间线保留 1 个整套片段，右键明确拆分才拆层")
                            .clicked()
                        {
                            self.vfx.set_lib_tab(1);
                        }
                        if w::chip(ui, theme, "单个组件", self.vfx.lib_tab == 0)
                            .on_hover_text("单个图层：点一下加到播放头，可跨特效自由组合")
                            .clicked()
                        {
                            self.vfx.set_lib_tab(0);
                        }
                    });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    // 第 61 轮：搜索框恢复整行宽（视图 / 排序挪到下方计数行右侧）。
                    ui.scope(|ui| {
                        ui.set_width((ui.available_width() - 10.0).max(80.0));
                        let sr = w::search_edit(
                            ui,
                            theme,
                            &mut self.vfx.search,
                            "搜索特效 / 组件…",
                        );
                        if self.vfx.focus_search {
                            sr.request_focus();
                            self.vfx.focus_search = false;
                        }
                        sr.on_hover_text(
                            "Ctrl+F 聚焦 · 空格分关键词 · 支持拼音 / 首字母与 /正则/ · Esc 清空",
                        );
                    });
                });
                ui.add_space(4.0);

                let tokens = search_tokens(&self.vfx.search);
                let tab = self.vfx.lib_tab;
                // 当前选中的分类（None = 全部）
                let sel_cat = self
                    .vfx
                    .cat_filter
                    .checked_sub(1)
                    .filter(|&i| i < self.vfx.categories.len());
                let sel_cat_name: Option<String> =
                    sel_cat.map(|i| self.vfx.categories[i].name.clone());
                // 只构造当前页签的列表：总特效（最多 1153 条）或组件（最多 8000+ 条）
                let mut indices: Vec<usize> = Vec::new();
                let mut comps: Vec<(usize, usize)> = Vec::new();
                if tab == 1 {
                    indices = self
                        .vfx
                        .effects
                        .iter()
                        .enumerate()
                        .filter(|(i, e)| {
                            let ok_cat =
                                sel_cat.map_or(true, |ci| self.vfx.effect_in_cat(ci, *i));
                            ok_cat && effect_matches_tokens(e, &tokens)
                        })
                        .map(|(i, _)| i)
                        .collect();
                } else if tab == 0 {
                    for k in 0..self.vfx.effects.len() {
                        let layers = paint::layers_of(k);
                        // 没搜索也没选分类：直接全收（组件库默认页，不再逐项拼小写）
                        if tokens.is_empty() && sel_cat.is_none() {
                            for l in 0..layers.len() {
                                comps.push((k, l));
                            }
                            continue;
                        }
                        let e = &self.vfx.effects[k];
                        let ename_lc = format!("{} {} {}{}", e.name, e.zh, e.en, pinyin_suffix(&e.zh)).to_lowercase();
                        let ekey_lc = e.key.to_lowercase();
                        for (l, d) in layers.iter().enumerate() {
                            let ok_cat =
                                sel_cat.map_or(true, |ci| self.vfx.comp_in_cat(ci, k, l));
                            let cname_all = format!("{} {} {}{}", d.name, d.zh, d.en, pinyin_suffix(&d.zh));
                            let ok_q = comp_matches_tokens(
                                &cname_all,
                                &ename_lc,
                                &ekey_lc,
                                e.source,
                                &tokens,
                            );
                            if ok_cat && ok_q {
                                comps.push((k, l));
                            }
                        }
                    }
                }
                self.vfx.apply_lib_sort(&mut indices, &mut comps);
                // 第 70 轮：收藏 / 最近 快捷筛选（只管整套特效）
                if tab == 1 && self.vfx.lib_special == 1 {
                    indices.retain(|&i| self.vfx.fav_keys.contains(self.vfx.effects[i].key));
                } else if tab == 1 && self.vfx.lib_special == 2 {
                    let mut ordered: Vec<usize> = Vec::new();
                    for k in &self.vfx.recent_keys {
                        if let Some(&i) = indices.iter().find(|&&i| self.vfx.effects[i].key == k.as_str()) {
                            ordered.push(i);
                        }
                    }
                    indices = ordered;
                }
                let show_count = if tab == 1 { indices.len() } else { comps.len() };
                // 当前选中分类里是不是本来就没东西（不是搜索筛掉的）
                let cat_empty_here = match (sel_cat, sel_cat_name.as_deref()) {
                    (Some(ci), Some(name)) if tokens.is_empty() => {
                        let n = if tab == 0 {
                            self.vfx.cat_comp_count(ci)
                        } else {
                            self.vfx.cat_effect_count(ci)
                        };
                        if n == 0 {
                            Some(name.to_string())
                        } else {
                            None
                        }
                    }
                    _ => None,
                };

                let mut nav_action: Option<usize> = None;
                let mut nav_special: Option<u8> = None;
                let mut new_cat_clicked = false;
                let mut ctx_cat: Option<(usize, egui::Pos2)> = None;
                let mut cat_edit_commit = false;
                let mut cat_edit_cancel = false;
                let mut cat_toast: Option<String> = None;
                // 主体区高度：横向布局里的子 ui 默认只按一行高算，必须显式量好传给滚动区
                let body_h = (ui.available_height() - 4.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    // 最左侧：竖排分类栏（全部 + 自定义分类 + ＋ 新建）；分类多了可滚轮滚动，不被底部裁掉
                    ui.allocate_ui_with_layout(
                        egui::vec2(66.0, body_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("vfx_cat_nav")
                        .max_height(body_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                        ui.vertical(|ui| {
                        ui.set_width(60.0);
                        ui.set_min_height(body_h);
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 5.0);
                        if w::chip(ui, theme, "全部", self.vfx.cat_filter == 0 && self.vfx.lib_special == 0).clicked() {
                            nav_action = Some(0);
                            nav_special = Some(0);
                        }
                        if tab == 1 {
                            if w::chip(ui, theme, "收藏", self.vfx.lib_special == 1)
                                .on_hover_text("只看收藏的整套特效；点卡片右上角「藏」收藏 / 取消")
                                .clicked()
                            {
                                nav_special = Some(if self.vfx.lib_special == 1 { 0 } else { 1 });
                            }
                            if w::chip(ui, theme, "最近", self.vfx.lib_special == 2)
                                .on_hover_text("按最近打开顺序显示整套特效（最多 16 套）")
                                .clicked()
                            {
                                nav_special = Some(if self.vfx.lib_special == 2 { 0 } else { 2 });
                            }
                        }
                        let mut style_header_done = false;
                        for ci in self.vfx.visible_cats(tab) {
                            let cname = self.vfx.categories[ci].name.clone();
                            if tab == 1 && !style_header_done && matches!(cname.as_str(), "写实" | "二次元" | "风格化") {
                                style_header_done = true;
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new("画风")
                                        .size(9.5)
                                        .color(theme.colors.text_3),
                                )
                                .on_hover_text("按画风筛选整套特效：写实 / 二次元 / 风格化");
                            }
                            // 第 73 轮：着色器单独起一个小标题（不和「画风」挤在一起）
                            if tab == 1 && auto_cat(&cname) == AutoCat::Shader {
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new("实时着色器")
                                        .size(9.5)
                                        .color(theme.colors.text_3),
                                )
                                .on_hover_text("25 套独立 GLSL 实时特效：不读贴图、每帧现算，放大不模糊");
                            }
                            // 第 80 轮：Godot / Unity / UE 转换特效单独起一个小标题
                            if tab == 1 && auto_cat(&cname) == AutoCat::Godot {
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new("外部引擎")
                                        .size(9.5)
                                        .color(theme.colors.text_3),
                                )
                                .on_hover_text("从 Godot / Unity / UE5 Niagara 转换接入的特效");
                            }
                            let resp = w::chip(ui, theme, &cname, self.vfx.cat_filter == ci + 1);
                            if resp.clicked() {
                                nav_action = Some(ci + 1);
                            }
                            if resp.secondary_clicked() {
                                ctx_cat = Some((
                                    ci,
                                    resp.interact_pointer_pos()
                                        .unwrap_or_else(|| resp.rect.center()),
                                ));
                            }
                        }
                        if w::chip(ui, theme, "＋", false)
                            .on_hover_text("新建分类")
                            .clicked()
                        {
                            new_cat_clicked = true;
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("分类")
                                .size(9.5)
                                .color(theme.colors.text_3),
                        )
                        .on_hover_text(
                            "分类栏：点「＋」新建；右键分类可重命名 / 删除；右键卡片可归入分类",
                        );
                    });
                        });
                        },
                    );
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 4.0).max(80.0));
                        ui.set_min_height(body_h);
                        // 行内编辑：新建 / 重命名分类
                        if self.vfx.cat_edit.is_some() {
                            let (is_new, title) =
                                match self.vfx.cat_edit.as_ref().and_then(|e| e.index) {
                                    Some(i) => (
                                        false,
                                        format!(
                                            "改「{}」",
                                            self.vfx
                                                .categories
                                                .get(i)
                                                .map(|c| c.name.as_str())
                                                .unwrap_or("")
                                        ),
                                    ),
                                    None => (true, "新分类".to_string()),
                                };
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(title).size(11.0).color(theme.colors.text_2),
                                );
                                if let Some(edit) = self.vfx.cat_edit.as_mut() {
                                    let resp = ui.add(
                                        TextEdit::singleline(&mut edit.buf)
                                            .hint_text(
                                                RichText::new(if is_new {
                                                    "分类名（最多 4 字）"
                                                } else {
                                                    "新的分类名"
                                                })
                                                .size(11.0),
                                            )
                                            .char_limit(CAT_NAME_MAX)
                                            .desired_width((ui.available_width() - 88.0).max(48.0))
                                            .font(FontId::proportional(12.0)),
                                    );
                                    if edit.fresh {
                                        resp.request_focus();
                                        edit.fresh = false;
                                    }
                                    if resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    {
                                        cat_edit_commit = true;
                                    }
                                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                        cat_edit_cancel = true;
                                    }
                                    if w::chip(ui, theme, "确定", true).clicked() {
                                        cat_edit_commit = true;
                                    }
                                    if w::chip(ui, theme, "取消", false).clicked() {
                                        cat_edit_cancel = true;
                                    }
                                }
                            });
                            ui.add_space(4.0);
                        }
                        // 计数行左侧只留精简数量（超宽截断，完整值见悬停），
                        // 右侧只放「排序 默认 / 名称 / 来源」；左栏固定为缩略图网格。
                        let sel_name_ref = sel_cat_name.as_deref();
                        let (count_text, count_hint) = if tab == 1 {
                            match sel_name_ref {
                                Some(_) => (
                                    format!("{} 套特效", show_count),
                                    "当前只看所选分类｜在视口里按 Alt（或点右上角「分层」）直接拆层：点层名选中并只看它，右键隐藏；右键卡片还能删除整层 / 归入分类",
                                ),
                                None => (
                                    format!("{} 套特效", show_count),
                                    "左键打开整套 · 右键：选组件 / 删除 / 归入分类；在视口里按 Alt 分层",
                                ),
                            }
                        } else {
                            match sel_name_ref {
                                Some(_) => (
                                    format!("{} 个组件", show_count),
                                    "当前只看所选分类｜点击卡片加到播放头 · 右键卡片可归入分类",
                                ),
                                None => (
                                    format!("{} 个组件", show_count),
                                    "点击卡片加到播放头 · 右键卡片可归入分类",
                                ),
                            }
                        };
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                // 排序（第 60 轮）：默认顺序 → 按名称 → 按来源。
                                let sort_mode = self.vfx.lib_sort.min(2);
                                let sort_label = match sort_mode {
                                    1 => "名称",
                                    2 => "来源",
                                    _ => "默认",
                                };
                                let next_name = match sort_mode {
                                    0 => "按名称（中文按拼音，English 按字母）",
                                    1 => "按来源（原生 / 引擎 / 序列帧 / 像素 / 写实 / 二次元 / 风格化 / 着色器）",
                                    _ => "默认顺序",
                                };
                                if w::chip(ui, theme, sort_label, sort_mode != 0)
                                    .on_hover_text(format!(
                                        "特效库排序：当前「{}」（点击切换为：{}）",
                                        sort_label, next_name
                                    ))
                                    .clicked()
                                {
                                    let next = (sort_mode + 1) % 3;
                                    self.vfx.lib_sort = next;
                                    self.toast(format!("特效库排序：{}", match next {
                                        1 => "按名称",
                                        2 => "按来源",
                                        _ => "默认顺序",
                                    }));
                                }
                                ui.add_space(4.0);
                                // 剩余左侧空间：数量文字（放不下就截断，完整信息在悬停里）。
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    let resp = ui.add(
                                        egui::Label::new(w::dim(
                                            theme,
                                            fit_card_label(&count_text, 8),
                                        ))
                                        .truncate(),
                                    );
                                    resp.on_hover_text(format!("{count_text}\n{count_hint}"));
                                });
                            });
                        });
                        ui.add_space(2.0);
                        let scroll_h = (body_h - 28.0).max(80.0);
                        if show_count == 0 {
                            if let Some(cname) = &cat_empty_here {
                                let h1 = if tab == 1 {
                                    format!("右键任意特效卡片 → 归入「{cname}」")
                                } else {
                                    format!("右键任意组件卡片 → 归入「{cname}」")
                                };
                                let cleared = w::empty_steps(
                                    ui,
                                    theme,
                                    if tab == 1 {
                                        "这个分类里还没有特效"
                                    } else {
                                        "这个分类里还没有组件"
                                    },
                                    &[h1.as_str(), "或者点左侧「＋」再建一个分类"],
                                    if tab == 1 { "看全部特效" } else { "看全部组件" },
                                );
                                if cleared {
                                    self.vfx.search.clear();
                                    self.vfx.cat_filter = 0;
                                    self.vfx.lib_special = 0;
                                }
                            } else {
                                let tip = if tab == 1 && self.vfx.lib_special == 1 && tokens.is_empty() {
                                    "点卡片右上角的「藏」即可收藏".to_string()
                                } else if tab == 1 && self.vfx.lib_special == 2 && tokens.is_empty() {
                                    "打开一套特效后会自动记在这里".to_string()
                                } else if tokens.is_empty() {
                                    "换个关键词，或点左侧「全部」".to_string()
                                } else {
                                    format!(
                                        "没匹配「{}」· 空格分隔多词（如 引擎 fire）",
                                        self.vfx.search.trim()
                                    )
                                };
                                let step2 = if tab == 1 && self.vfx.lib_special == 1 && tokens.is_empty() {
                                    "再点「藏」取消收藏 · 左栏「全部」看所有"
                                } else if tab == 1 && self.vfx.lib_special == 2 && tokens.is_empty() {
                                    "最多记 16 套 · 左栏点「全部」看所有"
                                } else if tab == 1 {
                                    "Alt 分层 / 右键隐藏 · 卡片右键可删组件"
                                } else {
                                    "卡片上只有名字，分类在左边栏选"
                                };
                                let cleared = w::empty_steps(
                                    ui,
                                    theme,
                                    if tab == 1 {
                                        if self.vfx.lib_special == 1 {
                                            "收藏夹还是空的"
                                        } else if self.vfx.lib_special == 2 {
                                            "还没有最近打开的特效"
                                        } else {
                                            "没有匹配的特效"
                                        }
                                    } else {
                                        "没有匹配的组件"
                                    },
                                    &[tip.as_str(), step2],
                                    "清空筛选",
                                );
                                if cleared {
                                    self.vfx.search.clear();
                                    self.vfx.cat_filter = 0;
                                    self.vfx.lib_special = 0;
                                }
                            }
                        } else {
                            let rows = (show_count + 1) / 2;
                            ui.scope(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                                egui::ScrollArea::vertical()
                                    .id_salt(if tab == 1 {
                                        "vfx_fx_scroll"
                                    } else {
                                        "vfx_comp_scroll"
                                    })
                                    .max_height(scroll_h)
                                    .auto_shrink([false, false])
                                    .show_rows(ui, 112.0, rows, |ui, row_range| {
                                        let avail = ui.available_width() - 4.0;
                                        let cw = ((avail - 8.0) / 2.0).max(88.0);
                                        for row in row_range {
                                            ui.horizontal(|ui| {
                                                let base_idx = row * 2;
                                                let end = show_count.min(base_idx + 2);
                                                for idx in base_idx..end {
                                                    if tab == 1 {
                                                        let i = indices[idx];
                                                        let e = &self.vfx.effects[i];
                                                        let tp = self.vfx.thumb_params(i);
                                                        let tb = if i == self.vfx.selected {
                                                            self.vfx.time
                                                        } else {
                                                            hero_time(i, e.dur)
                                                        };
                                                        let fav = self.vfx.fav_keys.contains(e.key);
                                                        let (resp, star_clicked) = effect_card(
                                                            ui,
                                                            theme,
                                                            e,
                                                            self.vfx.name_en,
                                                            i == self.vfx.selected,
                                                            fav,
                                                            cw,
                                                            &tp,
                                                            tb,
                                                        );
                                                        // 第 70 轮：收藏按钮优先，避免点「藏」同时打开特效
                                                        if star_clicked {
                                                            fav_click = Some(i);
                                                        } else if resp.clicked_by(egui::PointerButton::Primary) {
                                                            click_effect = Some(i);
                                                        }
                                                        if resp.secondary_clicked() {
                                                            ctx_effect = Some((
                                                                i,
                                                                resp.interact_pointer_pos()
                                                                    .unwrap_or_else(|| resp.rect.center()),
                                                            ));
                                                        }
                                                    } else {
                                                        let (k, l) = comps[idx];
                                                        let e = &self.vfx.effects[k];
                                                        let d = &paint::layers_of(k)[l];
                                                        let mut tp = effect_default_params(e);
                                                        tp.layers = 1u32 << l;
                                                        tp.gain_mul = 1.0;
                                                        // 卡片只传组件名字，不再拼「特效名 · 轨道」副标题
                                                        let resp = component_card(
                                                            ui,
                                                            theme,
                                                            d.display(self.vfx.name_en),
                                                            e.display_name(self.vfx.name_en),
                                                            e.color,
                                                            &tp,
                                                            comp_hero_time(k, l, e.dur),
                                                            cw,
                                                        );
                                                        if resp.clicked_by(egui::PointerButton::Primary) {
                                                            add_comp = Some((k, l));
                                                        }
                                                        if resp.secondary_clicked() {
                                                            ctx_comp = Some((
                                                                k,
                                                                l,
                                                                resp.interact_pointer_pos()
                                                                    .unwrap_or_else(|| resp.rect.center()),
                                                            ));
                                                        }
                                                    }
                                                }
                                            });
                                        }
                                    });
                            });
                        }
                    });
                });
                if let Some(f) = nav_action {
                    self.vfx.cat_filter = f;
                    self.vfx.lib_special = 0;
                }
                if let Some(s) = nav_special {
                    self.vfx.lib_special = s;
                    if s != 0 || nav_action == Some(0) {
                        self.vfx.cat_filter = 0;
                    }
                }
                if new_cat_clicked {
                    self.vfx.cat_edit = Some(CatEdit {
                        index: None,
                        buf: String::new(),
                        fresh: true,
                    });
                }
                if cat_edit_cancel {
                    self.vfx.cat_edit = None;
                }
                if cat_edit_commit {
                    if let Some(e) = self.vfx.cat_edit.take() {
                        let res = match e.index {
                            None => {
                                let cleaned = clean_cat_name(&e.buf);
                                self.vfx
                                    .add_category(&e.buf)
                                    .map(|_| format!("已新建分类「{cleaned}」"))
                            }
                            Some(i) => self.vfx.rename_category(i, &e.buf),
                        };
                        match res {
                            Ok(m) => {
                                cat_toast = Some(match self.vfx.save_categories() {
                                    Ok(()) => m,
                                    Err(err) => err,
                                });
                            }
                            Err(err) => {
                                // 留在编辑态，改完名字再确定
                                cat_toast = Some(err);
                                self.vfx.cat_edit = Some(e);
                            }
                        }
                    }
                }
                if let Some((k, l, pos)) = ctx_comp {
                    let d = &paint::layers_of(k)[l];
                    let title = format!("组件 · {}", d.name);
                    let items = self.vfx.comp_menu_items(k, l);
                    self.ctx_menu.open_at(pos, title, items);
                }
                if let Some((i, pos)) = ctx_effect {
                    let name = self.vfx.effects[i].display_name(self.vfx.name_en).to_string();
                    let items = self.vfx.layer_menu_items(i);
                    self.ctx_menu
                        .open_at(pos, format!("特效 · {} · 拆分组件", name), items);
                }
                if let Some((ci, pos)) = ctx_cat {
                    let cname = self
                        .vfx
                        .categories
                        .get(ci)
                        .map(|c| c.name.clone())
                        .unwrap_or_default();
                    use crate::cmd::{CtxItem, Exec};
                    let items = vec![
                        CtxItem::new(format!("重命名「{cname}」…"), Exec::VfxCatRename(ci)),
                        CtxItem::new(format!("删除分类「{cname}」"), Exec::VfxCatDelete(ci)),
                    ];
                    self.ctx_menu.open_at(pos, format!("分类 · {cname}"), items);
                }
                if let Some(m) = cat_toast {
                    self.toast(m);
                }
            });
        if let Some(i) = fav_click {
            if let Some(e) = self.vfx.effects.get(i) {
                let key = e.key.to_string();
                let name = e.display_name(self.vfx.name_en).to_string();
                if self.vfx.fav_keys.remove(&key) {
                    self.toast(format!("已取消收藏：{}", name));
                } else {
                    self.vfx.fav_keys.insert(key);
                    self.toast(format!("已收藏：{} · 左栏「收藏」可筛出", name));
                }
            }
        }
        if let Some((k, l)) = add_comp {
            let at = self.vfx.time;
            let i = self.vfx.add_component(k, l, at);
            let msg = self.vfx.clips.get(i).map(|c| {
                let layer = c.layer_name(self.vfx.name_en);
                let start = c.start;
                if k >= KIND_KEYS.len() {
                    let ename = self
                        .vfx
                        .effects
                        .get(k)
                        .map(|e| e.display_name(self.vfx.name_en))
                        .unwrap_or("");
                    format!("已添加组件：{} · {} @ {:.2} s", ename, layer, start)
                } else {
                    format!("已添加组件：{} @ {:.2} s", layer, start)
                }
            });
            if let Some(m) = msg {
                self.toast(m);
            }
        }
        if let Some(i) = click_effect {
            if i != self.vfx.selected {
                self.vfx.select(i);
                let name = self.vfx.effects[i].display_name(self.vfx.name_en);
                self.toast(format!(
                    "已打开整套特效「{}」· 1 个片段（不自动拆分，右键可拆分）",
                    name
                ));
            }
        }
    }

    // ── 右：检视器（特效参数）──────────────────────────────────
    fn vfx_right_panel(&mut self, ctx: &egui::Context, theme: &Theme) {
        let mut pending: Option<String> = None;
        let mut reset_clicked = false;
        let mut clip_split = false;
        let mut clip_explode_whole = false;
        let mut clip_dup = false;
        let mut clip_dup_side = false;
        let mut content_crop: Option<CropMode> = None;
        let mut content_restore = false;
        let mut tex_pick = false;
        let mut tex_restore = false;
        // 第 79 轮：序列帧图集（列、行、帧率）改动，处理时统一记一步撤销
        let mut tex_sheet_edit: Option<(u32, u32, f32)> = None;
        let mut arr_layout: Option<ArrayLayout> = None;
        let mut clip_del = false;
        let mut clip_deselect = false;
        // 第 35 轮起淡入 / 淡出按「哪一侧改了」记，多选时只动改的那一侧（None = 另一侧不动）
        let mut fade_edit: Option<(Option<f32>, Option<f32>)> = None;
        let mut fade_clear = false;
        // 第 38 轮：淡入淡出曲线（0 平滑 · 1 线性 · 2 缓起 · 3 缓落）+ 自动交叉淡化
        let mut fade_curve_edit: Option<u8> = None;
        // 第 40 轮：淡出独立曲线（Some(None) = 跟随淡入）、展开式交叉淡化、循环区间、关键帧
        let mut fade_out_curve_edit: Option<Option<u8>> = None;
        let mut xfade_click = false;
        let mut xfade_expand = false;
        let mut loop_in = false;
        let mut loop_out = false;
        let mut loop_clear = false;
        let mut key_add = false;
        let mut key_del = false;
        let mut key_clear = false;
        // 第 34 轮：片段播放速度（右栏「片段速度」卡）；第 35 轮起多选整组一起改
        let mut speed_edit: Option<f32> = None;
        let mut speed_reset = false;
        // 第 36 轮：速度曲线（0 匀速 · 1 渐快 · 2 渐慢 · 3 缓入缓出）与倒放；多选整组一起改
        let mut curve_edit: Option<u8> = None;
        let mut rev_edit: Option<bool> = None;
        // 第 35 轮：时长 / 偏移（多选整组一起改）
        let mut dur_edit: Option<f32> = None;
        let mut off_edit: Option<f32> = None;
        let snap_before = self.vfx.snapshot();
        let (wmin, wdef, wmax) = crate::insp_pages::right_panel_widths(ctx);
        egui::SidePanel::right("vfx_inspector_v78b")
            .resizable(true)
            .default_width(wdef)
            .width_range(wmin..=wmax)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                ui.set_min_width(ui.available_width()); // 撑满面板宽度，否则 egui 会把记忆宽度塌到 min
                let full = ui.max_rect();
                w::paint_panel_bg(ui, theme);
                ui.painter().vline(
                    full.left() + 0.5,
                    full.y_range(),
                    Stroke::new(1.0_f32, theme.colors.line),
                );
                // v0.78.0：Blender 风格右栏 —— 左侧图标页签竖栏 + 底部「＋」自定义页
                ui_kit::inspector::follow_selection(&mut self.inspector, 1, self.vfx.selected);
                let tabs = crate::insp_pages::VFX_TABS;
                ui_kit::inspector::rail(ui, theme, &mut self.inspector, 1, &tabs, full);
                let crect = ui_kit::inspector::content_rect(full);
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(crect)
                        .layout(Layout::top_down(Align::Min)),
                );
                let ui = &mut child;
                match crate::insp_pages::page_of(&self.inspector, 1, tabs.len()) {
                    ui_kit::inspector::Page::Builtin(0) => {
                let vfx = &mut self.vfx;
                // 选中片段变化：把它的参数载入滑块（只载一次，之后滑块改动写回片段）
                if vfx.selected_clip != vfx.loaded_clip {
                    vfx.loaded_clip = vfx.selected_clip;
                    if let Some(c) = vfx.selected_clip.and_then(|i| vfx.clips.get(i)).cloned() {
                        vfx.load_sliders_from(&c.params);
                    }
                }
                let sel_clip = vfx.selected_clip.and_then(|i| vfx.clips.get(i)).cloned();
                let eff_name = vfx.effects[vfx.selected].display_name(vfx.name_en);
                let eff_key = vfx.effects[vfx.selected].key;
                let dur = vfx.duration();
                let eff_color = sel_clip
                    .as_ref()
                    .map(|c| c.params.graded())
                    .unwrap_or_else(|| paint::grade_color(vfx.color, vfx.hue, vfx.sat, vfx.warm));
                let c = Color32::from_rgb(eff_color[0], eff_color[1], eff_color[2]);

                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(12.0);
                    if let Some(clip) = &sel_clip {
                        ui.label(
                            RichText::new(format!("图层 · {}", clip.layer_name(vfx.name_en)))
                                .size(13.0)
                                .strong()
                                .color(theme.colors.text_2),
                        );
                        if clip.locked {
                            ui.label(
                                RichText::new("已锁定")
                                    .size(10.0)
                                    .color(theme.colors.warn),
                            );
                        }
                        if clip.group != 0 {
                            ui.label(
                                RichText::new(format!("组 {}", clip.group))
                                    .size(10.0)
                                    .color(theme.colors.accent),
                            );
                        }
                    } else {
                        ui.label(
                            RichText::new(eff_name)
                                .size(13.0)
                                .strong()
                                .color(theme.colors.text_1),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} · {:.2} s · {} 层",
                                eff_key,
                                dur,
                                vfx.clips.iter().filter(|c| c.kind == vfx.selected).count()
                            ))
                            .size(11.0)
                            .color(theme.colors.text_3),
                        );
                    }
                });
                if let Some(clip) = &sel_clip {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(12.0);
                        let sp = VfxClip::clamp_speed(clip.speed);
                        let head = if (sp - 1.0).abs() > 1e-4 {
                            format!(
                                "起始 {:.2} s · 时长 {:.2} s · 偏移 {:.2} s · 速度 {:.2}×",
                                clip.start, clip.dur, clip.offset, sp
                            )
                        } else {
                            format!(
                                "起始 {:.2} s · 时长 {:.2} s · 偏移 {:.2} s",
                                clip.start, clip.dur, clip.offset
                            )
                        };
                        ui.label(
                            RichText::new(head)
                                .size(10.5)
                                .color(theme.colors.text_2),
                        );
                    });
                }
                let sel_n = vfx.selected_list().len();
                if sel_n > 1 {
                    // 第 40 轮：多选摘要加上「已选 N 段 · 总长 x.xx s」
                    let sel_idxs = vfx.selected_list();
                    let total_dur: f32 = sel_idxs
                        .iter()
                        .filter_map(|&i| vfx.clips.get(i))
                        .map(|c| c.dur.max(0.0))
                        .sum();
                    let (span_lo, span_hi) = sel_idxs.iter().filter_map(|&i| vfx.clips.get(i)).fold(
                        (f32::INFINITY, f32::NEG_INFINITY),
                        |(lo, hi), c| (lo.min(c.start), hi.max(c.end())),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(format!("已选 {} 段 · 总长 {:.2} s", sel_n, total_dur))
                                .size(11.0)
                                .strong()
                                .color(theme.colors.accent),
                        );
                        ui.label(
                            RichText::new(format!(
                                "（跨 {:.2}–{:.2} s · 拖动一起移 / Delete 一起删）",
                                span_lo.min(span_hi),
                                span_hi.max(span_lo)
                            ))
                            .size(10.0)
                            .color(theme.colors.text_3),
                        );
                    });
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(12.0);
                    if w::chip(ui, theme, "基本", vfx.basic)
                        .on_hover_text("常用：颜色 / 位置与大小 / 循环区间 / 地面动效（选中图层时含时长 / 淡入淡出 / 速度 / 关键帧）")
                        .clicked()
                    {
                        vfx.basic = true;
                    }
                    if w::chip(ui, theme, "高级", !vfx.basic)
                        .on_hover_text("进阶：发射器 / 粒子 / 材质 / 噪声与力场")
                        .clicked()
                    {
                        vfx.basic = false;
                    }
                    if sel_clip.is_some() {
                        ui.add_space(4.0);
                        let whole_n = sel_clip
                            .as_ref()
                            .filter(|c| c.is_whole())
                            .map(|c| paint::layers_of(c.kind).len());
                        if let Some(n) = whole_n {
                            if w::accent_button(ui, theme, &format!("拆分为 {} 个图层", n))
                                .on_hover_text("只有你明确点这里才把整套特效拆成 N 个独立图层片段；不点就一直是整套")
                                .clicked()
                            {
                                clip_explode_whole = true;
                            }
                        }
                        if sel_clip.as_ref().map_or(false, |c| !c.is_whole())
                            && w::chip(ui, theme, "切开", false)
                            .on_hover_text("快捷键 S：在播放头把这个图层切成两段\n也可直接 Alt+点时间线片段，或开「刀片」模式（B）点哪切哪")
                            .clicked()
                        {
                            clip_split = true;
                        }
                        if w::chip(ui, theme, "复制", false)
                            .on_hover_text("复制这个图层到播放头")
                            .clicked()
                        {
                            clip_dup = true;
                        }
                        if w::chip(ui, theme, "取消选中", false)
                            .on_hover_text("回到整套特效：滑块作用于当前特效的全部图层")
                            .clicked()
                        {
                            clip_deselect = true;
                        }
                    }
                });
                if sel_clip.is_some() {
                    // 第 70 轮：删除是危险操作，单独一行靠右放，不再紧挨着「复制 / 取消选中」。
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if w::danger_chip(ui, theme, "删除图层")
                                .on_hover_text("快捷键 Delete / Backspace：从时间线删掉这个图层（可 Ctrl+Z 撤销）")
                                .clicked()
                            {
                                clip_del = true;
                            }
                        });
                    });
                }
                ui.add_space(4.0);
                let mut sec = vfx.sec_open;

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 12.0).max(100.0));

                                if vfx.basic {
                                // 第 58 轮：基本页只放常用项。循环区间 / 地面动效默认收起，
                                // 标题里直接带当前摘要（如「循环区间 · 整段循环」「地面动效 · 光波」），
                                // 不展开也知道现在是什么状态；时间类卡片只在选中图层后出现。
                                // 第 73 轮 · 实时着色器（GLSL）参数卡：只在选中着色器特效时出现
                                if vfx.current().is_shader() {
                                    let sh_summary = format!(
                                        "强度 {:.2} · 细节 {:.0}% · 扭曲 {:.0}%",
                                        vfx.brightness,
                                        vfx.noise.clamp(0.0, 1.0) * 100.0,
                                        vfx.turbulence.clamp(0.0, 1.0) * 100.0
                                    );
                                    w::section_card_summary(
                                        ui,
                                        theme,
                                        "着色器",
                                        &sh_summary,
                                        "实时 GLSL 片段着色器：每一帧按视口分辨率现算，放大不糊。强度控制整体亮度；细节控制噪声倍频（火舌 / 星云 / 闪电的纹理密度）；扭曲让能量边缘和纹理随时间轻微摆动。颜色、位置与大小、旋转、片段速度、淡入淡出、裁剪同样作用于着色器。",
                                        &mut sec[12],
                                        |ui| {
                                            ui.horizontal(|ui| {
                                                w::prop_label(ui, theme, "强度", 58.0);
                                                w::drag_value(ui, &mut vfx.brightness, 0.02, 8.0)
                                                    .on_hover_text("整体发光强度（0.2–3 最自然，可推到 8 做爆闪）");
                                                ui.label(w::dim(theme, "×"));
                                            });
                                            ui.horizontal(|ui| {
                                                w::prop_label(ui, theme, "细节", 58.0);
                                                w::drag_value(ui, &mut vfx.noise, 0.005, 1.0)
                                                    .on_hover_text("纹理细节密度：0 = 大块柔和，1 = 密集火舌 / 星尘 / 闪电分叉");
                                                ui.label(w::dim(theme, "0–1"));
                                            });
                                            ui.horizontal(|ui| {
                                                w::prop_label(ui, theme, "扭曲", 58.0);
                                                w::drag_value(ui, &mut vfx.turbulence, 0.005, 1.0)
                                                    .on_hover_text("能量边缘与内部纹理的摆动幅度：0 = 稳定，1 = 剧烈翻涌");
                                                ui.label(w::dim(theme, "0–1"));
                                            });
                                            ui.label(w::dim(
                                                theme,
                                                "GLSL 实时 · 视口 / 缩略图放大不模糊",
                                            ));
                                        },
                                    );
                                }
                                let rng0 = vfx.loop_range();
                                let loop_summary = match (vfx.loop_on, rng0) {
                                    (true, Some((a, b))) => {
                                        format!("{:.2}–{:.2} s 循环中", a, b)
                                    }
                                    (false, Some((a, b))) => {
                                        format!("已设 {:.2}–{:.2} s", a, b)
                                    }
                                    _ => "整段循环".to_string(),
                                };
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "循环区间",
                                    &loop_summary,
                                    "把播放头拖到起点按 I（或点「入点 = 播放头」），再拖到终点按 O；开启「区间循环」后预览与导出都只在区间内走。",
                                    &mut sec[0],
                                    |ui| {
                                    let dur_show = vfx.timeline_duration();
                                    let rng = vfx.loop_range();
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                        if w::chip(ui, theme, "入点 = 播放头", false)
                                            .on_hover_text("快捷键 I：把当前播放头位置设为循环入点")
                                            .clicked()
                                        {
                                            loop_in = true;
                                        }
                                        if w::chip(ui, theme, "出点 = 播放头", false)
                                            .on_hover_text("快捷键 O：把当前播放头位置设为循环出点")
                                            .clicked()
                                        {
                                            loop_out = true;
                                        }
                                        if rng.is_some() {
                                            if w::chip(ui, theme, "区间循环", vfx.loop_on)
                                                .on_hover_text("开启后预览只在入点–出点之间循环播放")
                                                .clicked()
                                            {
                                                vfx.loop_on = !vfx.loop_on;
                                            }
                                            if w::chip(ui, theme, "清除", false)
                                                .on_hover_text("清除循环入点 / 出点，回到整条时间线循环")
                                                .clicked()
                                            {
                                                loop_clear = true;
                                            }
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "入点", 46.0);
                                        let ra = w::drag_value(ui, &mut vfx.loop_a, 0.01, 64.0);
                                        if ra.changed() {
                                            vfx.loop_a = vfx.loop_a.clamp(0.0, dur_show);
                                            if vfx.loop_b > vfx.loop_a + 0.05 {
                                                vfx.loop_on = true;
                                                vfx.sync_export_to_loop();
                                            }
                                        }
                                        ui.label(w::dim(theme, "s"));
                                        w::prop_label(ui, theme, "出点", 46.0);
                                        let rb = w::drag_value(ui, &mut vfx.loop_b, 0.01, 64.0);
                                        if rb.changed() {
                                            vfx.loop_b = vfx.loop_b.clamp(0.0, dur_show);
                                            if vfx.loop_b > vfx.loop_a + 0.05 {
                                                vfx.loop_on = true;
                                                vfx.sync_export_to_loop();
                                            }
                                        }
                                        ui.label(w::dim(theme, "s"));
                                    });
                                    match (vfx.loop_on && rng.is_some(), rng) {
                                        (true, Some((a, b))) => {
                                            ui.label(w::dim(
                                                theme,
                                                format!("{:.2}–{:.2} s（{:.2} s）· 预览循环 · 导出默认跟区间", a, b, b - a),
                                            ));
                                        }
                                        (_, Some((a, b))) => {
                                            ui.label(w::dim(
                                                theme,
                                                format!("已设 {:.2}–{:.2} s，点「区间循环」后生效", a, b),
                                            ));
                                        }
                                        _ => {
                                            ui.label(w::dim(theme, "未设区间 · 按整条时间线循环"));
                                        }
                                    }
                                });

                                let color_summary = format!(
                                    "#{:02X}{:02X}{:02X}",
                                    vfx.color[0], vfx.color[1], vfx.color[2]
                                );
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "颜色",
                                    &color_summary,
                                    "色板点一下换主色；饱和度 / 色相偏移 / 冷暖作用于整个配方的全部色阶。选中图层时只改这一层，未选中时改当前特效全部图层。",
                                    &mut sec[1],
                                    |ui| {
                                    gradient_bar(ui, theme, c);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                                        for (nm, rgb) in COLOR_SWATCHES {
                                            if color_swatch(ui, theme, rgb, vfx.color == rgb, nm)
                                                .clicked()
                                            {
                                                vfx.color = rgb;
                                            }
                                        }
                                    });
                                    ui.add_space(3.0);
                                    hue_strip(ui, theme, &mut vfx.color);
                                    let sat_stops = [
                                        dc(paint::grade_color(vfx.color, 0.0, 0.0, 0.0)),
                                        dc(paint::grade_color(vfx.color, 0.0, 1.0, 0.0)),
                                        dc(paint::grade_color(vfx.color, 0.0, 2.0, 0.0)),
                                    ];
                                    grad_slider(
                                        ui,
                                        theme,
                                        "饱和度",
                                        &mut vfx.sat,
                                        0.0,
                                        2.0,
                                        &sat_stops,
                                        |v| format!("{:.0}%", v * 100.0),
                                        "0% 去色成灰 · 100% 原样 · 200% 更浓且略提亮",
                                    );
                                    let mut hue_stops = Vec::with_capacity(13);
                                    for i in 0..=12 {
                                        let h = -180.0 + i as f32 * 30.0;
                                        hue_stops.push(dc(paint::grade_color(
                                            vfx.color,
                                            h,
                                            vfx.sat.max(0.7),
                                            0.0,
                                        )));
                                    }
                                    grad_slider(
                                        ui,
                                        theme,
                                        "色相偏移",
                                        &mut vfx.hue,
                                        -180.0,
                                        180.0,
                                        &hue_stops,
                                        |v| format!("{:+.0}°", v),
                                        "整个配方绕色环旋转：火变蓝、变紫、变绿都靠它",
                                    );
                                    let warm_stops = [
                                        dc(paint::grade_color(vfx.color, 0.0, vfx.sat, -1.0)),
                                        dc(paint::grade_color(vfx.color, 0.0, vfx.sat, 0.0)),
                                        dc(paint::grade_color(vfx.color, 0.0, vfx.sat, 1.0)),
                                    ];
                                    grad_slider(
                                        ui,
                                        theme,
                                        "冷暖",
                                        &mut vfx.warm,
                                        -1.0,
                                        1.0,
                                        &warm_stops,
                                        |v| format!("{:+.0}", v * 100.0),
                                        "-100 偏冷蓝 · 0 原样 · +100 偏暖金",
                                    );
                                    ui.horizontal(|ui| {
                                        if w::chip(ui, theme, "还原主色", false)
                                            .on_hover_text("主色回到当前特效默认，色相 / 饱和度 / 冷暖归零")
                                            .clicked()
                                        {
                                            vfx.color = vfx.effects[vfx.selected].color;
                                            vfx.hue = 0.0;
                                            vfx.sat = 1.0;
                                            vfx.warm = 0.0;
                                        }
                                        ui.label(w::dim(
                                            theme,
                                            format!(
                                                "RGB {} {} {}",
                                                vfx.color[0], vfx.color[1], vfx.color[2]
                                            ),
                                        ))
                                        .on_hover_text(
                                            "色板点一下换主色；主色相沿色环连续挑；饱和度 / 色相偏移 / 冷暖作用于整个配方的全部色阶。选中组件时只改这个组件，未选中时改当前特效全部组件。",
                                        );
                                    });
                                });

                                // 第 53 轮：地面互动动效（按下发亮光波 / 地裂）
                                let floor_summary = format!(
                                    "{} · {:.1} m",
                                    paint::FLOOR_FX_NAMES[(vfx.floor_fx & 3) as usize],
                                    vfx.floor_radius
                                );
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "地面动效",
                                    &floor_summary,
                                    "踩中落点那一下地面发亮并往四周推：光波照亮网格、放射光刺；地裂炸开分叉裂缝、碎石和余烬。颜色 / 位置 / 缩放 / 淡入淡出跟随当前特效；选中图层只改这一层。雷电 / 爆炸 / 暗影冲击默认「光波 + 地裂」，魔法阵 / 治疗光环默认「光波」。地面颜色自动跟随主色，延迟可拖时间线片段底部的绿色菱形。",
                                    &mut sec[2],
                                    |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                        for (mode, label, tip) in [
                                            (0u8, paint::FLOOR_FX_NAMES[0], "关闭地面互动（老工程默认关闭）"),
                                            (1u8, paint::FLOOR_FX_NAMES[1], "按地板：落点亮起，光环 / 网格受光 / 放射光刺一起向四周扩散"),
                                            (2u8, paint::FLOOR_FX_NAMES[2], "砸地板：从落点炸开分叉裂纹，带烧红亮缝、碎石与余烬"),
                                            (3u8, paint::FLOOR_FX_NAMES[3], "地裂的同时向外推开一圈发光冲击波"),
                                        ] {
                                            if w::chip(ui, theme, label, vfx.floor_fx & 3 == mode)
                                                .on_hover_text(tip)
                                                .clicked()
                                            {
                                                vfx.floor_fx = mode;
                                            }
                                        }
                                    });
                                    ui.add_space(2.0);
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "延迟", 58.0);
                                        w::drag_value(ui, &mut vfx.floor_delay, 0.01, 64.0)
                                            .on_hover_text("也可以直接拖时间线片段底部的绿色菱形标记来对齐落地瞬间");
                                        ui.label(w::dim(theme, "s（0–3）"));
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "半径", 58.0);
                                        w::drag_value(ui, &mut vfx.floor_radius, 0.01, 64.0);
                                        ui.label(w::dim(theme, "m（0.6–6）"));
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "强度", 58.0);
                                        w::drag_value(ui, &mut vfx.floor_power, 0.01, 64.0);
                                        ui.label(w::dim(theme, "×（0.2–2）"));
                                    });
                                    ui.label(w::dim(theme, "选中图层只改这一层 · 延迟可拖时间线上的绿色菱形"));
                                });

                                let pos_summary = if vfx.selected_content_cropped() {
                                    match vfx.selected_uv_crop() {
                                        Some(uv) => format!(
                                            "{:+.1},{:+.1} · {:.2}× · {:+.0}° · 裁·{}",
                                            vfx.ox, vfx.oz, vfx.scale, vfx.rot, VfxState::crop_label(uv)
                                        ),
                                        None => format!(
                                            "{:+.1},{:+.1} · {:.2}× · {:+.0}°",
                                            vfx.ox, vfx.oz, vfx.scale, vfx.rot
                                        ),
                                    }
                                } else {
                                    format!(
                                        "{:+.1},{:+.1} · {:.2}× · {:+.0}°",
                                        vfx.ox, vfx.oz, vfx.scale, vfx.rot
                                    )
                                };
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "位置与大小",
                                    &pos_summary,
                                    "预览里直接拖：框内移动 · 右下角方块缩放 · 顶部圆点旋转（Shift 按 15° 吸附）；滚轮缩放 · Shift+滚轮旋转。选中图层只动这一层，没选中动整层。",
                                    &mut sec[3],
                                    |ui| {
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "左右 X", 58.0);
                                        w::drag_value(ui, &mut vfx.ox, 0.01, 64.0);
                                        ui.label(w::dim(theme, "m"));
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "前后 Z", 58.0);
                                        w::drag_value(ui, &mut vfx.oz, 0.01, 64.0);
                                        ui.label(w::dim(theme, "m"));
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "缩放", 58.0);
                                        w::drag_value(ui, &mut vfx.scale, 0.005, 64.0);
                                        ui.label(w::dim(theme, "×"));
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "旋转", 58.0);
                                        w::drag_value(ui, &mut vfx.rot, 0.2, 64.0);
                                        ui.label(w::dim(theme, "°（-180–180）"));
                                    });
                                    // 第 67 轮 · 内容拆分：直接对材质 / 序列帧做「切掉一半，只留一半」
                                    // 第 70 轮：2×2 小状态图高亮当前保留的半区 + 已切时直接给「还原整张」强调按钮
                                    ui.add_space(2.0);
                                    let crop_uv = vfx.selected_uv_crop();
                                    let cropped = vfx.selected_content_cropped();
                                    let crop_lbl = crop_uv
                                        .map(VfxState::crop_label)
                                        .unwrap_or_else(|| "整张".to_string());
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        crop_mini_map(ui, theme, crop_uv);
                                        ui.vertical(|ui| {
                                            ui.label(w::dim(theme, "内容拆分（只留一部分，不拉伸）"));
                                            ui.label(w::body_small(
                                                theme,
                                                if cropped {
                                                    format!("当前保留：{}（高亮区域）", crop_lbl)
                                                } else {
                                                    "当前：整张（未裁切）".to_string()
                                                },
                                            ));
                                        });
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                        for (label, mode, tip) in [
                                            ("只留左半", CropMode::KeepLeft, "把材质从中间竖着切开，只保留左半边（再点一次继续切成左半的左半）"),
                                            ("只留右半", CropMode::KeepRight, "把材质从中间竖着切开，只保留右半边"),
                                            ("只留上半", CropMode::KeepTop, "把材质从中间横着切开，只保留上半边"),
                                            ("留下半", CropMode::KeepBottom, "把材质从中间横着切开，只保留下半边"),
                                        ] {
                                            if w::chip(ui, theme, label, false).on_hover_text(tip).clicked() {
                                                content_crop = Some(mode);
                                            }
                                        }
                                        if cropped {
                                            if w::accent_button(ui, theme, "还原整张")
                                                .on_hover_text("把材质裁切还原成整张（默认状态）")
                                                .clicked()
                                            {
                                                content_restore = true;
                                            }
                                        } else if w::chip(ui, theme, "还原整张", false)
                                            .on_hover_text("把材质裁切还原成整张（默认状态）")
                                            .clicked()
                                        {
                                            content_restore = true;
                                        }
                                    });
                                    // 第 78 轮 · 换贴图：用任意 PNG 替换这个组件（整套或单个拆出来的层）的材质
                                    ui.add_space(4.0);
                                    let tex_target = vfx.tex_override_target_index();
                                    let tex_kind = tex_target.and_then(|i| vfx.clips.get(i)).map(|c| c.kind);
                                    let tex_cur = tex_target
                                        .and_then(|i| vfx.clips.get(i))
                                        .map(|c| c.tex_override.clone())
                                        .unwrap_or_default();
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                        ui.label(w::dim(theme, "组件贴图"));
                                        match tex_kind {
                                            Some(k) if !VfxState::kind_has_texture(k) => {
                                                ui.label(w::dim(theme, "实时着色器由 GLSL 现算，没有贴图可换"));
                                            }
                                            Some(_) => {
                                                if tex_cur.is_empty() {
                                                    ui.label(w::body_small(theme, "原贴图"));
                                                } else {
                                                    let name = std::path::Path::new(&tex_cur)
                                                        .file_name()
                                                        .and_then(|n| n.to_str())
                                                        .unwrap_or("自定义贴图");
                                                    ui.label(w::body_small(theme, format!("自定义：{name}")));
                                                }
                                                if w::chip(ui, theme, "换贴图…", false)
                                                    .on_hover_text("选一张图片替换当前组件的原材质（PNG / JPG / WebP / GIF / BMP / TGA）；GIF 自动循环播放，序列帧图集可在下方填列 × 行 / 帧率。整张保持宽高比，可撤销，随工程保存。")
                                                    .clicked()
                                                {
                                                    tex_pick = true;
                                                }
                                                if !tex_cur.is_empty()
                                                    && w::chip(ui, theme, "还原原贴图", false)
                                                        .on_hover_text("清除自定义贴图，恢复这个组件原本的材质（可撤销）")
                                                        .clicked()
                                                {
                                                    tex_restore = true;
                                                }
                                            }
                                            None => {
                                                ui.label(w::dim(theme, "已拆成多层：先在时间线选中一个组件，再换它的贴图"));
                                            }
                                        }
                                    });
                                    // 第 79 轮 · 序列帧图集 / GIF 动图设置（只对已换自定义贴图的组件显示）
                                    if !tex_cur.is_empty() && tex_kind.map_or(false, VfxState::kind_has_texture) {
                                        if VfxState::tex_path_is_gif(&tex_cur) {
                                            ui.horizontal_wrapped(|ui| {
                                                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                                ui.label(w::dim(theme, "动画贴图"));
                                                ui.label(w::body_small(theme, "GIF 动图：按每帧延时自动循环播放，无需设置"));
                                            });
                                        } else {
                                            let cur_sheet = tex_target
                                                .and_then(|i| vfx.clips.get(i))
                                                .map(|c| c.tex_sheet.clamped())
                                                .unwrap_or_default();
                                            let mut cols = cur_sheet.cols as f32;
                                            let mut rows = cur_sheet.rows as f32;
                                            let mut fps = cur_sheet.fps;
                                            ui.horizontal_wrapped(|ui| {
                                                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                                ui.label(w::dim(theme, "序列帧"));
                                                let r1 = w::drag_value(ui, &mut cols, 0.05, 38.0).on_hover_text("横向切几列（1–32）");
                                                ui.label(w::dim(theme, "列 ×"));
                                                let r2 = w::drag_value(ui, &mut rows, 0.05, 38.0).on_hover_text("纵向切几行（1–32）");
                                                ui.label(w::dim(theme, "行"));
                                                ui.label(w::dim(theme, "帧率"));
                                                let r3 = w::drag_value(ui, &mut fps, 0.1, 42.0).on_hover_text("每秒播放多少帧；0 = 静态只显示第 1 帧");
                                                ui.label(w::dim(theme, "fps"));
                                                if r1.changed() || r2.changed() || r3.changed() {
                                                    tex_sheet_edit = Some((
                                                        cols.round().clamp(1.0, 32.0) as u32,
                                                        rows.round().clamp(1.0, 32.0) as u32,
                                                        fps.clamp(0.0, 60.0),
                                                    ));
                                                }
                                            });
                                            ui.horizontal_wrapped(|ui| {
                                                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                                for (lbl, c, r) in [("1×1 整张", 1u32, 1u32), ("2×2", 2, 2), ("4×4", 4, 4), ("8×8", 8, 8)] {
                                                    if w::chip(ui, theme, lbl, cur_sheet.cols == c && cur_sheet.rows == r).clicked() {
                                                        tex_sheet_edit = Some((c, r, if cur_sheet.fps > 0.0 { cur_sheet.fps } else { 12.0 }));
                                                    }
                                                }
                                                let hint = if cur_sheet.is_animated() {
                                                    format!("{}×{} @ {:.0} fps · {} 帧循环", cur_sheet.cols, cur_sheet.rows, cur_sheet.fps, cur_sheet.frame_count())
                                                } else if cur_sheet.is_sheet() {
                                                    format!("{}×{} · 静态第 1 帧（帧率调到 >0 才动）", cur_sheet.cols, cur_sheet.rows)
                                                } else {
                                                    "整张静态（切成多格会自动按 12 fps 播）".to_string()
                                                };
                                                ui.label(w::dim(theme, hint));
                                            });
                                        }
                                    }
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                        if w::chip(ui, theme, "回到中心", false)
                                            .on_hover_text("左右 X / 前后 Z 归零（缩放 / 旋转不变）")
                                            .clicked()
                                        {
                                            vfx.ox = 0.0;
                                            vfx.oz = 0.0;
                                        }
                                        if w::chip(ui, theme, "原大小", false)
                                            .on_hover_text("缩放回到 1×（位置不变）")
                                            .clicked()
                                        {
                                            vfx.scale = 1.0;
                                        }
                                        if w::chip(ui, theme, "转正", false)
                                            .on_hover_text("旋转回到 0°（位置 / 缩放不变）")
                                            .clicked()
                                        {
                                            vfx.rot = 0.0;
                                        }
                                        if w::chip(ui, theme, "复制到旁边", false)
                                            .on_hover_text(
                                                "复制一份同样的特效，向右错开 1.2 m（先在时间线或预览里选中一个组件）",
                                            )
                                            .clicked()
                                        {
                                            clip_dup_side = true;
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "阵列份数", 58.0);
                                        w::drag_value(ui, &mut vfx.dup_count, 0.05, 52.0);
                                        ui.label(w::dim(theme, "份（1–12）"));
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "时间错开", 58.0);
                                        w::drag_value(ui, &mut vfx.dup_stagger, 0.01, 64.0);
                                        ui.label(w::dim(theme, "s/份（0 = 同一时刻）"));
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                        if w::chip(ui, theme, "排成一排", false)
                                            .on_hover_text("复制 N 份，沿左右方向等间距排开（往右）")
                                            .clicked()
                                        {
                                            arr_layout = Some(ArrayLayout::Row);
                                        }
                                        if w::chip(ui, theme, "排成纵列", false)
                                            .on_hover_text("复制 N 份，沿前后方向等间距排开（往里）")
                                            .clicked()
                                        {
                                            arr_layout = Some(ArrayLayout::Column);
                                        }
                                        if w::chip(ui, theme, "围成环形", false)
                                            .on_hover_text("复制 N 份，以原组件为圆心围成一圈")
                                            .clicked()
                                        {
                                            arr_layout = Some(ArrayLayout::Ring);
                                        }
                                    });
                                    });

                                // 第 35 轮：时长与偏移（多选整组一起改）
                                // 第 58 轮：只有选中图层时才显示时间类卡片；没选中时给一行提示，不再摆 4 张空卡。
                                if sel_clip.is_some() {
                                let dur_summary = vfx
                                    .selected_clip
                                    .and_then(|i| vfx.clips.get(i))
                                    .map(|cc| format!("{:.2} s · 偏移 {:.2} s", cc.dur, cc.offset))
                                    .unwrap_or_default();
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "时长与偏移",
                                    &dur_summary,
                                    "时长 = 片段在时间线上占多久；偏移 = 片段开头对应特效自身第几秒。也可以直接拖时间线片段两边缘改时长。",
                                    &mut sec[4],
                                    |ui| {
                                    if let Some(i) = vfx.selected_clip {
                                        let (mut cdur, mut coff) = vfx
                                            .clips
                                            .get(i)
                                            .map(|cc| (cc.dur, cc.offset))
                                            .unwrap_or((0.0, 0.0));
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "时长", 58.0);
                                            let r = w::drag_value(ui, &mut cdur, 0.01, 64.0);
                                            if r.changed() {
                                                dur_edit = Some(cdur);
                                            }
                                            ui.label(w::dim(theme, "s（0.05–30）"));
                                        });
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "偏移", 58.0);
                                            let r = w::drag_value(ui, &mut coff, 0.01, 64.0);
                                            if r.changed() {
                                                off_edit = Some(coff);
                                            }
                                            ui.label(w::dim(theme, "s（0–60）"));
                                        });
                                        if sel_n > 1 {
                                            ui.label(w::dim(
                                                theme,
                                                format!(
                                                    "已选 {} 段：拖数值框会把这几段一起设成同一个值（时间线起点不动，Ctrl+Z 一步撤销）。",
                                                    sel_n
                                                ),
                                            ));
                                        } else {
                                            ui.label(w::dim(
                                                theme,
                                                "时长 = 片段在时间线上占多久；偏移 = 片段开头对应特效自身第几秒（裁掉片头 / 分割后的右段会自动加偏移，动画接得上）。也可以直接拖时间线片段两边缘改时长。",
                                            ));
                                        }
                                    } else {
                                        ui.label(w::dim(
                                            theme,
                                            "在时间线或预览里选中一个组件片段后，这里能直接改它的时长和偏移。",
                                        ));
                                    }
                                });

                                // 第 33 轮：淡入 / 淡出（第 35 轮起多选整组一起套用）
                                let fade_summary = match vfx.selected_clip.and_then(|i| vfx.clips.get(i)) {
                                    Some(cc) => format!("入 {:.2} · 出 {:.2} s", cc.fade_in, cc.fade_out),
                                    None => "未选片段".to_string(),
                                };
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "淡入淡出",
                                    &fade_summary,
                                    "调图层的淡入 / 淡出（秒）与曲线，还能一键与下一段自动交叉淡化。随工程保存。",
                                    &mut sec[5],
                                    |ui| {
                                    if let Some(i) = vfx.selected_clip {
                                        let (mut fi, mut fo, cdur) = vfx
                                            .clips
                                            .get(i)
                                            .map(|cc| (cc.fade_in, cc.fade_out, cc.dur))
                                            .unwrap_or((0.0, 0.0, 0.0));
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "淡入", 58.0);
                                            let r = w::drag_value(ui, &mut fi, 0.01, 64.0);
                                            if r.changed() {
                                                fade_edit = Some((Some(fi), None));
                                            }
                                            ui.label(w::dim(theme, "s"));
                                        });
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "淡出", 58.0);
                                            let r = w::drag_value(ui, &mut fo, 0.01, 64.0);
                                            if r.changed() {
                                                fade_edit = Some((None, Some(fo)));
                                            }
                                            ui.label(w::dim(theme, "s"));
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                            if w::chip(ui, theme, "淡入 0.20 s", fi > 0.0 && (fi - 0.2).abs() < 0.005)
                                                .on_hover_text("淡入设成 0.20 s（其余的淡出不动）")
                                                .clicked()
                                            {
                                                fade_edit = Some((Some(0.2), None));
                                            }
                                            if w::chip(ui, theme, "淡出 0.20 s", fo > 0.0 && (fo - 0.2).abs() < 0.005)
                                                .on_hover_text("淡出设成 0.20 s（其余的淡入不动）")
                                                .clicked()
                                            {
                                                fade_edit = Some((None, Some(0.2)));
                                            }
                                            if w::chip(ui, theme, "两头 0.20 s", (fi - 0.2).abs() < 0.005 && (fo - 0.2).abs() < 0.005)
                                                .on_hover_text("淡入、淡出都设成 0.20 s")
                                                .clicked()
                                            {
                                                fade_edit = Some((Some(0.2), Some(0.2)));
                                            }
                                            if w::chip(ui, theme, "清除淡入淡出", false)
                                                .on_hover_text("淡入 / 淡出归零（Ctrl+Z 可撤销）")
                                                .clicked()
                                            {
                                                fade_clear = true;
                                            }
                                        });
                                        // 第 38 轮：淡入淡出曲线（单选 / 多选整组一起改）
                                        // 第 40 轮：淡入 / 淡出曲线分开设置，可自由混搭（如 入「缓起」+ 出「缓落」）
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                            w::prop_label(ui, theme, "入曲线", 58.0);
                                            let cur_in = vfx
                                                .clips
                                                .get(i)
                                                .map(|cc| cc.fade_curve)
                                                .unwrap_or(0);
                                            for cv in 0u8..4 {
                                                if w::chip(
                                                    ui,
                                                    theme,
                                                    VfxClip::fade_curve_name(cv),
                                                    cur_in == cv,
                                                )
                                                .on_hover_text(format!(
                                                    "淡入曲线：{}",
                                                    VfxClip::fade_curve_desc(cv)
                                                ))
                                                .clicked()
                                                {
                                                    fade_curve_edit = Some(cv);
                                                }
                                            }
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                            w::prop_label(ui, theme, "出曲线", 58.0);
                                            let cur_out_opt = vfx.clips.get(i).and_then(|cc| cc.fade_out_curve);
                                            // 「跟随入」：淡出沿用淡入那条曲线（默认）
                                            if w::chip(ui, theme, "跟随入", cur_out_opt.is_none())
                                                .on_hover_text("淡出沿用淡入的曲线（点右侧任意曲线可单独指定淡出曲线）")
                                                .clicked()
                                            {
                                                fade_out_curve_edit = Some(None);
                                            }
                                            for cv in 0u8..4 {
                                                let active = cur_out_opt == Some(cv);
                                                if w::chip(
                                                    ui,
                                                    theme,
                                                    VfxClip::fade_curve_name(cv),
                                                    active,
                                                )
                                                .on_hover_text(format!(
                                                    "淡出曲线：{}（独立于淡入曲线）",
                                                    VfxClip::fade_curve_desc(cv)
                                                ))
                                                .clicked()
                                                {
                                                    fade_out_curve_edit = Some(Some(cv));
                                                }
                                            }
                                        });
                                        // 第 38 轮：自动交叉淡化 —— 把下一段往前挪出重叠，前段淡出 / 后段淡入 = 重叠时长
                                        // 第 40 轮：加「展开式」——两段各往交界延伸一半过渡时长，总长不变
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                            w::prop_label(ui, theme, "过渡", 58.0);
                                            let r = w::drag_value(ui, &mut vfx.xfade_secs, 0.01, 64.0);
                                            if r.changed() {
                                                vfx.xfade_secs = vfx.xfade_secs.clamp(0.05, 30.0);
                                            }
                                            ui.label(w::dim(theme, "s"));
                                            if w::chip(ui, theme, "自动交叉淡化", false)
                                                .on_hover_text(
                                                    "把「下一段」整体往前挪，与这一段重叠 过渡 秒；前段淡出 = 后段淡入 = 重叠时长（同曲线下两段权重互补，交界处不闪黑）。多选时按起点排序、相邻两两依次建立；整步 Ctrl+Z 可撤销",
                                                )
                                                .clicked()
                                            {
                                                xfade_click = true;
                                            }
                                            if w::chip(ui, theme, "展开式", false)
                                                .on_hover_text(
                                                    "展开式交叉淡化：前段时长延长、后段起点提前，各让一半过渡时长 → 两段在交界处重叠 过渡 秒，总长不变；同样按 过渡 秒建立淡出 / 淡入",
                                                )
                                                .clicked()
                                            {
                                                xfade_expand = true;
                                            }
                                        });
                                        // 播放头就在片段里时，顺手显示该片段的淡入淡出权重（和预览同一公式）
                                        let w_txt = vfx
                                            .clips
                                            .get(i)
                                            .and_then(|cc| {
                                                let local = vfx.time - cc.start;
                                                if local >= 0.0 && local <= cc.dur {
                                                    Some(format!(
                                                        " · 播放头 {:.2} s 处权重 {:.0}%",
                                                        vfx.time,
                                                        cc.fade_gain(local) * 100.0
                                                    ))
                                                } else {
                                                    None
                                                }
                                            })
                                            .unwrap_or_default();
                                        if sel_n > 1 {
                                            ui.label(w::dim(
                                                theme,
                                                format!(
                                                    "已选 {} 段：改淡入 / 淡出 / 曲线会一起套用到全部选中片段（各段按自己的片段时长夹紧；清除淡入淡出也是整组一起清；自动交叉淡化按起点两两相邻建立）。数值框里显示的是主选中片段的 {}。",
                                                    sel_n,
                                                    format!(
                                                        "淡入 {:.2} s · 淡出 {:.2} s · 时长 {:.2} s",
                                                        vfx.clips.get(i).map(|cc| cc.fade_in).unwrap_or(0.0),
                                                        vfx.clips.get(i).map(|cc| cc.fade_out).unwrap_or(0.0),
                                                        cdur
                                                    )
                                                ),
                                            ));
                                        } else {
                                            ui.label(w::dim(
                                                theme,
                                                format!(
                                                    "当前 {:.2} s 入 · {:.2} s 出 · 曲线「{}」· 片段时长 {:.2} s{}。时间线片段两头按曲线画出渐变楔形，拖顶部两角的小圆点也能调；淡入 + 淡出 不超过片段时长，淡入淡出与曲线随工程保存。",
                                                    vfx.clips.get(i).map(|cc| cc.fade_in).unwrap_or(0.0),
                                                    vfx.clips.get(i).map(|cc| cc.fade_out).unwrap_or(0.0),
                                                    VfxClip::fade_curve_name(
                                                        vfx.clips.get(i).map(|cc| cc.fade_curve).unwrap_or(0)
                                                    ),
                                                    cdur,
                                                    w_txt
                                                ),
                                            ));
                                        }
                                    } else {
                                        ui.label(w::dim(
                                            theme,
                                            "在时间线或预览里选中一个组件片段后，这里能调它的淡入 / 淡出（秒）与曲线（平滑 / 线性 / 缓起 / 缓落），还能一键与下一段自动交叉淡化。预览按所选曲线加权透明度，淡入淡出与曲线随工程保存。",
                                        ));
                                    }
                                });

                                // 第 34 轮：片段播放速度
                                let speed_summary = match vfx.selected_clip.and_then(|i| vfx.clips.get(i)) {
                                    Some(cc) => format!(
                                        "{:.2}× · {}{}",
                                        VfxClip::clamp_speed(cc.speed),
                                        VfxClip::curve_name(cc.curve),
                                        if cc.reverse { " · 倒放" } else { "" }
                                    ),
                                    None => "未选片段".to_string(),
                                };
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "片段速度",
                                    &speed_summary,
                                    "改图层内部动画的快慢（0.10–8.00×），时间线起点 / 时长不变，随工程保存。",
                                    &mut sec[6],
                                    |ui| {
                                    if let Some(i) = vfx.selected_clip {
                                        let (mut sp, cdur, coff, ccurve, crev) = vfx
                                            .clips
                                            .get(i)
                                            .map(|cc| {
                                                (
                                                    VfxClip::clamp_speed(cc.speed),
                                                    cc.dur,
                                                    cc.offset,
                                                    VfxClip::clamp_curve(cc.curve),
                                                    cc.reverse,
                                                )
                                            })
                                            .unwrap_or((1.0, 0.0, 0.0, 0, false));
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "速度", 58.0);
                                            let r = w::drag_value(ui, &mut sp, 0.01, 64.0);
                                            if r.changed() {
                                                speed_edit = Some(sp);
                                            }
                                            ui.label(w::dim(theme, "×（0.10–8.00）"));
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                            for (v, nm) in
                                                [(0.5_f32, "0.5×"), (1.0, "1× 原速"), (2.0, "2×"), (3.0, "3×")]
                                            {
                                                if w::chip(ui, theme, nm, (sp - v).abs() < 0.005)
                                                    .on_hover_text(format!(
                                                        "把片段速度设成 {:.2}×（时间线起点 / 时长不变）",
                                                        v
                                                    ))
                                                    .clicked()
                                                {
                                                    speed_edit = Some(v);
                                                }
                                            }
                                            if w::chip(ui, theme, "归原速", false)
                                                .on_hover_text("速度归 1.00×（Ctrl+Z 可撤销）")
                                                .clicked()
                                            {
                                                speed_reset = true;
                                            }
                                        });
                                        // 第 36 轮：速度曲线（渐快 / 渐慢 / 缓入缓出）+ 倒放——同一张卡里第二行，不另开重复卡片
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "曲线", 58.0);
                                            ui.horizontal_wrapped(|ui| {
                                                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                                for cv in 0u8..4 {
                                                    if w::chip(
                                                        ui,
                                                        theme,
                                                        VfxClip::curve_name(cv),
                                                        ccurve == cv,
                                                    )
                                                    .on_hover_text(format!(
                                                        "速度曲线：{}——{}（整段跨过的特效时间 = 速度 × 时长，不变）",
                                                        VfxClip::curve_name(cv),
                                                        VfxClip::curve_desc(cv)
                                                    ))
                                                    .clicked()
                                                    {
                                                        curve_edit = Some(cv);
                                                    }
                                                }
                                                if w::chip(ui, theme, "倒放", crev)
                                                    .on_hover_text(
                                                        "倒放：片段从末尾的特效时间倒着播回开头（时间线位置 / 时长不变，和曲线可叠加）",
                                                    )
                                                    .clicked()
                                                {
                                                    rev_edit = Some(!crev);
                                                }
                                            });
                                        });
                                        let sp_now = vfx
                                            .clips
                                            .get(i)
                                            .map(|cc| VfxClip::clamp_speed(cc.speed))
                                            .unwrap_or(1.0);
                                        let end_t = vfx
                                            .clips
                                            .get(i)
                                            .map(|cc| cc.effect_time_at(cdur))
                                            .unwrap_or(coff);
                                        if sel_n > 1 {
                                            ui.label(w::dim(
                                                theme,
                                                format!(
                                                    "已选 {} 段：设速度 / 曲线 / 倒放会一起套用到全部选中片段（当前主选中 {:.2}× · {}，时间线时长不变；归原速也是整组一起归 1×）。",
                                                    sel_n,
                                                    sp_now,
                                                    VfxClip::curve_name(ccurve)
                                                ),
                                            ));
                                        } else {
                                            ui.label(w::dim(
                                                theme,
                                                format!(
                                                    "当前 {:.2}× · 曲线「{}」{}：只改片段内部动画的快慢，时间线里的起点 / 时长不变；整段跨过的特效时间 {:.2} s 起，末尾对应特效自身时间 {:.2} s。速度 / 曲线 / 倒放随工程保存，复制 / 分割出的片段自动继承。",
                                                    sp_now,
                                                    VfxClip::curve_name(ccurve),
                                                    if crev { " · 倒放" } else { "" },
                                                    coff,
                                                    end_t,
                                                ),
                                            ));
                                        }
                                    } else {
                                        ui.label(w::dim(
                                            theme,
                                            "在时间线或预览里选中一个组件片段后，这里能改它的播放速度（0.10–8.00×）。改速度只影响片段内部动画的快慢，时间线起点 / 时长不变，随工程保存。",
                                        ));
                                    }
                                });

                                // 第 40 轮：参数关键帧（强度 / 大小 / 色相 / 亮度）——时间线上以菱形标记显示
                                let key_summary = match sel_clip.as_ref() {
                                    Some(cc) => {
                                        let total: usize = (0u8..KEY_PROP_COUNT as u8)
                                            .map(|p| cc.key_count(p) as usize)
                                            .sum();
                                        if total == 0 {
                                            "无关键帧".to_string()
                                        } else {
                                            format!("{} 个关键帧", total)
                                        }
                                    }
                                    None => "未选片段".to_string(),
                                };
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "参数关键帧",
                                    &key_summary,
                                    "给图层的强度 / 大小 / 色相 / 亮度打关键帧，时间线上用菱形标记；随片段复制 / 分割 / 保存。",
                                    &mut sec[7],
                                    |ui| {
                                    if let Some(clip) = &sel_clip {
                                        let local = (vfx.time - clip.start).clamp(0.0, clip.dur.max(0.0));
                                        let in_clip = vfx.time >= clip.start - 1e-4
                                            && vfx.time <= clip.end() + 1e-4;
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                            w::prop_label(ui, theme, "属性", 58.0);
                                            for p in 0u8..KEY_PROP_COUNT as u8 {
                                                let cnt = clip.key_count(p);
                                                let label = if cnt > 0 {
                                                    format!("{} ({})", key_prop_name(p), cnt)
                                                } else {
                                                    key_prop_name(p).to_string()
                                                };
                                                if w::chip(ui, theme, &label, vfx.key_prop == p)
                                                    .on_hover_text(format!(
                                                        "{}关键帧：{}（在片段内按时间线性过渡）",
                                                        key_prop_name(p),
                                                        match p {
                                                            0 => "乘在片段透明度权重上（0–1）",
                                                            1 => "乘在整体缩放上（0.05–4）",
                                                            2 => "加到色相偏移上（−180°–180°）",
                                                            _ => "乘在亮度上（0–4）",
                                                        }
                                                    ))
                                                    .clicked()
                                                {
                                                    vfx.key_prop = p;
                                                    vfx.key_val = clip
                                                        .key_value(p, local)
                                                        .unwrap_or_else(|| key_prop_default(p));
                                                }
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "数值", 58.0);
                                            let r = w::drag_value(ui, &mut vfx.key_val, 0.01, 64.0);
                                            let (lo, hi) = key_prop_range(vfx.key_prop);
                                            if r.changed() {
                                                vfx.key_val = vfx.key_val.clamp(lo, hi);
                                            }
                                            ui.label(w::dim(
                                                theme,
                                                format!(
                                                    "（{}–{}）· 播放头 {:.2} s{}",
                                                    if lo.fract() == 0.0 { format!("{:.0}", lo) } else { format!("{:.2}", lo) },
                                                    if hi.fract() == 0.0 { format!("{:.0}", hi) } else { format!("{:.2}", hi) },
                                                    vfx.time,
                                                    if in_clip { "" } else { "（片段外，按首/尾关键帧保持）" }
                                                ),
                                            ));
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                            if w::chip(ui, theme, "在播放头打关键帧", false)
                                                .on_hover_text("在当前播放头位置给所选属性加一个关键帧（同一位置已有则改值；Ctrl+Z 可撤销）")
                                                .clicked()
                                            {
                                                key_add = true;
                                            }
                                            if w::chip(ui, theme, "删最近关键帧", false)
                                                .on_hover_text("删除播放头 ±0.08 s 内离它最近的那个所选属性关键帧")
                                                .clicked()
                                            {
                                                key_del = true;
                                            }
                                            if w::chip(ui, theme, "清空关键帧", false)
                                                .on_hover_text("清空这个片段的全部参数关键帧（Ctrl+Z 可撤销）")
                                                .clicked()
                                            {
                                                key_clear = true;
                                            }
                                        });
                                        if clip.keys.is_empty() {
                                            ui.label(w::dim(
                                                theme,
                                                "还没有关键帧：选属性 → 填数值 → 点「在播放头打关键帧」，时间线片段底部会出现菱形标记；相邻两个关键帧之间线性过渡，左端外保持首值、右端外保持尾值。",
                                            ));
                                        } else {
                                            let mut cnts: Vec<String> = Vec::new();
                                            let mut vals: Vec<String> = Vec::new();
                                            for p in 0u8..KEY_PROP_COUNT as u8 {
                                                let n = clip.key_count(p);
                                                if n > 0 {
                                                    cnts.push(format!("{} {} 个", key_prop_name(p), n));
                                                    if let Some(v) = clip.key_value(p, local) {
                                                        vals.push(format!("{} {:.2}", key_prop_name(p), v));
                                                    }
                                                }
                                            }
                                            ui.label(w::dim(
                                                theme,
                                                format!(
                                                    "关键帧：{}。播放头 {:.2} s 处：{}。时间线菱形＝关键帧（青 强度 · 橙 大小 · 紫 色相 · 金 亮度）。",
                                                    cnts.join(" · "),
                                                    local,
                                                    if vals.is_empty() { "—".to_string() } else { vals.join(" · ") }
                                                ),
                                            ));
                                        }
                                    } else {
                                        ui.label(w::dim(
                                            theme,
                                            "在时间线上选中一个组件片段后，可以给它的强度 / 大小 / 色相 / 亮度打关键帧：选属性、填数值、点「在播放头打关键帧」。关键帧随片段复制 / 分割 / 保存，时间线上用菱形标记。",
                                        ));
                                    }
                                });
                                } else {
                                    ui.label(w::dim(theme, "选中一个图层后，这里显示 时长与偏移 / 淡入淡出 / 片段速度 / 参数关键帧。"));
                                }
                                } else {
                                // 第 58 轮：发射器 / 粒子 / 材质 / 噪声收进「高级」页，基本页不再被它们撑长。
                                let em_summary = format!(
                                    "{} · r {:.2} m · {:.0}/s",
                                    SHAPE_NAMES[vfx.shape % 4],
                                    vfx.radius,
                                    vfx.rate
                                );
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "发射器",
                                    &em_summary,
                                    "粒子发射的形状、半径与每秒速率。",
                                    &mut sec[8],
                                    |ui| {
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "形状", 58.0);
                                        egui::ComboBox::from_id_salt("fx_shape")
                                            .selected_text(SHAPE_NAMES[vfx.shape % 4])
                                            .width(92.0)
                                            .show_ui(ui, |ui| {
                                                for (i, n) in SHAPE_NAMES.iter().enumerate() {
                                                    ui.selectable_value(&mut vfx.shape, i, *n);
                                                }
                                            });
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "半径", 58.0);
                                        w::drag_value(ui, &mut vfx.radius, 0.01, 64.0);
                                        ui.label(w::dim(theme, "m"));
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "速率", 58.0);
                                        w::drag_value(ui, &mut vfx.rate, 0.5, 64.0);
                                        ui.label(w::dim(theme, "个/秒"));
                                    });
                                });

                                let pt_summary = format!(
                                    "{:.2} s · {:.1} m/s · {} 个 · 大小 {:.3}",
                                    vfx.lifetime, vfx.speed_p, vfx.count, vfx.size
                                );
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "粒子",
                                    &pt_summary,
                                    "粒子的生命周期、速度、大小与数量。",
                                    &mut sec[9],
                                    |ui| {
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "生命周期", 58.0);
                                        w::drag_value(ui, &mut vfx.lifetime, 0.01, 64.0);
                                        ui.label(w::dim(theme, "s"));
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "速度", 58.0);
                                        w::drag_value(ui, &mut vfx.speed_p, 0.02, 64.0);
                                        ui.label(w::dim(theme, "m/s"));
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "大小", 58.0);
                                        w::drag_value(ui, &mut vfx.size, 0.005, 64.0);
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "数量", 58.0);
                                        w::drag_value(ui, &mut vfx.count, 1.0, 64.0);
                                    });
                                });

                                let mat_summary = format!(
                                    "{} · 高光色 #{:02X}{:02X}{:02X} · 亮度 {:.2}",
                                    paint::BLEND_NAMES[(vfx.blend as usize) % paint::BLEND_NAMES.len()],
                                    vfx.hi[0],
                                    vfx.hi[1],
                                    vfx.hi[2],
                                    vfx.brightness
                                );
                                w::section_card_summary(
                                    ui,
                                    theme,
                                    "材质",
                                    &mat_summary,
                                    "渲染器、混合模式、高光色与亮度、高光强度。混合模式决定这一层怎么叠到下面的层和舞台上。",
                                    &mut sec[10],
                                    |ui| {
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "渲染器", 58.0);
                                        ui.label(w::body_small(theme, "精灵 · 拖尾 · 耀斑 · 光晕"));
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                        w::prop_label(ui, theme, "混合模式", 58.0);
                                        for (bi, nm) in paint::BLEND_NAMES.iter().enumerate() {
                                            if w::chip(ui, theme, nm, vfx.blend as usize == bi)
                                                .on_hover_text(match bi {
                                                    0 => "加色：越叠越亮，适合火焰 / 雷电 / 光效",
                                                    1 => "滤色：亮部提亮、暗部保留，叠在场景上更柔和",
                                                    2 => "叠加：对比更强、颜色更饱满炽烈",
                                                    _ => "正常：按原色铺上去，不吃背景亮度，适合烟尘 / 浓雾 / 法阵",
                                                })
                                                .clicked()
                                            {
                                                vfx.blend = bi as u8;
                                            }
                                        }
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                                        w::prop_label(ui, theme, "高光色", 58.0);
                                        for (nm, rgb) in HI_SWATCHES {
                                            if color_swatch(ui, theme, rgb, vfx.hi == rgb, nm)
                                                .clicked()
                                            {
                                                vfx.hi = rgb;
                                            }
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "高光强度", 58.0);
                                        w::drag_value(ui, &mut vfx.hi_amt, 0.01, 64.0);
                                        ui.label(w::dim(theme, "0–1"));
                                    });
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "亮度", 58.0);
                                        w::drag_value(ui, &mut vfx.brightness, 0.02, 64.0);
                                    });
                                });

                                let noise_summary = format!(
                                    "噪 {:.2} · 湍 {:.2} · 重力 {:.2} · 尾 {:.2}",
                                    vfx.noise, vfx.turbulence, vfx.gravity, vfx.trail
                                );
                                w::section_card_summary(
                                        ui,
                                        theme,
                                        "噪声与力场",
                                        &noise_summary,
                                        "噪声强度、湍流、重力与拖尾长度。",
                                        &mut sec[11],
                                        |ui| {
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "噪声强度", 58.0);
                                            w::drag_value(ui, &mut vfx.noise, 0.01, 64.0);
                                        });
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "湍流", 58.0);
                                            w::drag_value(ui, &mut vfx.turbulence, 0.01, 64.0);
                                        });
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "重力", 58.0);
                                            w::drag_value(ui, &mut vfx.gravity, 0.01, 64.0);
                                        });
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "拖尾长度", 58.0);
                                            w::drag_value(ui, &mut vfx.trail, 0.01, 64.0);
                                        });
                                    });
                                }

                                ui.add_space(2.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                    if w::chip(ui, theme, "重置全部参数", false)
                                        .on_hover_text("发射器 / 粒子 / 材质 / 噪声全部回到默认值")
                                        .clicked()
                                    {
                                        reset_clicked = true;
                                    }
                                });
                                ui.add_space(12.0);
                            });
                        });
                    });
                vfx.sec_open = sec;
                    }
                    ui_kit::inspector::Page::Builtin(1) => self.rules_page(ui, theme),
                    ui_kit::inspector::Page::Builtin(_) => self.libraries_page(ui, theme),
                    ui_kit::inspector::Page::Custom(ci) => {
                        ui_kit::inspector::custom_page(ui, theme, &mut self.inspector, 1, ci);
                    }
                }
            });
        if snap_before != self.vfx.snapshot() {
            self.vfx.write_sliders_to_clips();
        }
        if let Some((fi, fo)) = fade_edit {
            // 第 35 轮：单选走 set_clip_fade，多选整组套用（只动改了的那一侧）
            match self.vfx.set_selected_fades(fi, fo) {
                Ok(m) if !m.is_empty() => pending = Some(m),
                Ok(_) => {}
                Err(e) => pending = Some(e),
            }
        }
        if fade_clear {
            match self.vfx.clear_selected_fades() {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if let Some(cv) = fade_curve_edit {
            match self.vfx.set_selected_fade_curve(cv) {
                Ok(m) if !m.is_empty() => pending = Some(m),
                Ok(_) => {}
                Err(e) => pending = Some(e),
            }
        }
        if xfade_click {
            let secs = self.vfx.xfade_secs;
            match self.vfx.auto_crossfade_selected(secs) {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        // 第 40 轮：淡出独立曲线 / 展开式交叉淡化 / 循环区间 / 关键帧
        if let Some(cv) = fade_out_curve_edit {
            match self.vfx.set_selected_fade_out_curve(cv) {
                Ok(m) if !m.is_empty() => pending = Some(m),
                Ok(_) => {}
                Err(e) => pending = Some(e),
            }
        }
        if xfade_expand {
            let secs = self.vfx.xfade_secs;
            match self.vfx.expand_crossfade_selected(secs) {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if loop_in {
            pending = Some(self.vfx.set_loop_in());
        }
        if loop_out {
            pending = Some(self.vfx.set_loop_out());
        }
        if loop_clear {
            pending = Some(self.vfx.clear_loop());
        }
        if key_add {
            match self.vfx.add_key_for_selected(self.vfx.key_prop, self.vfx.key_val) {
                Ok(m) if !m.is_empty() => pending = Some(m),
                Ok(_) => {}
                Err(e) => pending = Some(e),
            }
        }
        if key_del {
            match self.vfx.remove_key_near_playhead(self.vfx.key_prop) {
                Ok(m) if !m.is_empty() => pending = Some(m),
                Ok(_) => {}
                Err(e) => pending = Some(e),
            }
        }
        if key_clear {
            match self.vfx.clear_selected_keys() {
                Ok(m) if !m.is_empty() => pending = Some(m),
                Ok(_) => {}
                Err(e) => pending = Some(e),
            }
        }
        if let Some(sp) = speed_edit {
            // 第 35 轮：单选走 set_clip_speed，多选整组一起设成同一倍率
            match self.vfx.set_selected_speeds(sp) {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if speed_reset {
            match self.vfx.reset_selected_speeds() {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        // 第 36 轮：速度曲线 / 倒放（单选多选都走选中的整组）
        if let Some(cv) = curve_edit {
            match self.vfx.set_selected_curve(cv) {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if let Some(rv) = rev_edit {
            match self.vfx.set_selected_reverse(rv) {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if let Some(d) = dur_edit {
            match self.vfx.set_selected_duration(d) {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if let Some(o) = off_edit {
            match self.vfx.set_selected_offset(o) {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if clip_split {
            match self.vfx.split_selected() {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if clip_dup {
            match self.vfx.duplicate_selected() {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if clip_dup_side {
            match self.vfx.duplicate_selected_offset(1.2) {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if let Some(mode) = content_crop {
            match self.vfx.crop_selected_content(mode) {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if content_restore {
            match self.vfx.restore_selected_content() {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if tex_pick {
            if let Err(e) = self.vfx.open_tex_dialog() {
                pending = Some(e);
            }
        }
        if tex_restore {
            match self.vfx.restore_tex_override() {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if let Some((cols, rows, fps)) = tex_sheet_edit {
            match self.vfx.set_tex_sheet_target(cols, rows, fps, 0) {
                Ok(m) if !m.is_empty() => pending = Some(m),
                Ok(_) => {}
                Err(e) => pending = Some(e),
            }
        }
        if let Some(layout) = arr_layout {
            let n = self.vfx.dup_count.round().clamp(1.0, 12.0) as usize;
            let stagger = if self.vfx.dup_stagger.is_finite() {
                self.vfx.dup_stagger.clamp(0.0, 2.0)
            } else {
                0.0
            };
            match self.vfx.duplicate_array(n, layout, stagger) {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if clip_explode_whole {
            match self.vfx.explode_selected_whole() {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if clip_del {
            match self.vfx.delete_selected() {
                Ok(m) => pending = Some(m),
                Err(e) => pending = Some(e),
            }
        }
        if clip_deselect {
            self.vfx.clear_selection();
            self.vfx.loaded_clip = None;
        }
        if reset_clicked {
            self.vfx.reset_params();
            self.vfx.write_sliders_to_clips();
            pending = Some("已重置全部特效参数".to_string());
        }
        if let Some(m) = pending {
            self.toast(m);
        }
    }

    // ── 中：预览视口 + 悬浮工具条 ───────────────────────────────
    fn vfx_center(&mut self, ctx: &egui::Context, theme: &Theme) {
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                // 第 37 轮：记下视口矩形（逻辑点），导出截屏时按它裁出视口
                self.vfx.vp_rect = full;
                w::paint_canvas_bg(ui, theme);

                let e = self.vfx.current().clone();
                let t = self.vfx.time;
                let rc = self.vfx.render_clips();
                let mut fp = self.vfx.preview_params();
                // 第 52 轮：时间线为空时舞台环境色 / 反光 / 人物轮廓光切回中性，
                // 不沿用上一个特效的主色（否则清空后地面还残留绿 / 红晕）
                if rc.is_empty() {
                    fp.color = [232, 226, 214];
                    fp.hue = 0.0;
                    fp.sat = 1.0;
                    fp.warm = 0.0;
                    fp.hi = paint::DEFAULT_HI;
                    fp.hi_amt = 0.0;
                    fp.blend = 0;
                    fp.brightness = 1.0;
                }

                paint::vfx_viewport_clips(
                    &ui.painter_at(full),
                    full,
                    theme,
                    &fp,
                    &rc,
                    t,
                    self.vfx.stage,
                    self.vfx.cam,
                );

                // 第 40 轮：导出画幅裁剪框（导出面板打开且画幅不是「原始」、未在导出时显示；框内拖动移动取景）
                let show_crop = self.vfx.export.open
                    && self.vfx.export.aspect != 0
                    && !self.vfx.exporting();
                let crop_rect_now = if show_crop {
                    Some(crate::vfx_export::aspect_rect_in_vp(
                        full,
                        self.vfx.export.aspect,
                        self.vfx.export.crop_cx,
                        self.vfx.export.crop_cy,
                    ))
                } else {
                    None
                };
                if let Some(cr) = crop_rect_now {
                    let pp = ui.painter_at(full);
                    let dim = Color32::from_rgba_unmultiplied(6, 5, 4, 138);
                    let zero = CornerRadius::ZERO;
                    if cr.top() > full.top() + 0.5 {
                        pp.rect_filled(
                            Rect::from_min_max(full.min, egui::pos2(full.right(), cr.top())),
                            zero,
                            dim,
                        );
                    }
                    if cr.bottom() < full.bottom() - 0.5 {
                        pp.rect_filled(
                            Rect::from_min_max(egui::pos2(full.left(), cr.bottom()), full.max),
                            zero,
                            dim,
                        );
                    }
                    if cr.left() > full.left() + 0.5 {
                        pp.rect_filled(
                            Rect::from_min_max(
                                egui::pos2(full.left(), cr.top()),
                                egui::pos2(cr.left(), cr.bottom()),
                            ),
                            zero,
                            dim,
                        );
                    }
                    if cr.right() < full.right() - 0.5 {
                        pp.rect_filled(
                            Rect::from_min_max(
                                egui::pos2(cr.right(), cr.top()),
                                egui::pos2(full.right(), cr.bottom()),
                            ),
                            zero,
                            dim,
                        );
                    }
                    // 三分构图参考线（很淡）
                    for k in 1..3 {
                        let u = k as f32 / 3.0;
                        pp.hline(
                            cr.left()..=cr.right(),
                            cr.top() + cr.height() * u,
                            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 30)),
                        );
                        pp.vline(
                            cr.left() + cr.width() * u,
                            cr.top()..=cr.bottom(),
                            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 30)),
                        );
                    }
                    let acc = theme.colors.accent;
                    pp.rect_stroke(
                        cr,
                        CornerRadius::same(2),
                        Stroke::new(1.8_f32, Colors::alpha(acc, 235)),
                        StrokeKind::Inside,
                    );
                    // 四角把手
                    let hl = 14.0_f32;
                    for (cx, cy, dx, dy) in [
                        (cr.left(), cr.top(), 1.0_f32, 1.0_f32),
                        (cr.right(), cr.top(), -1.0, 1.0),
                        (cr.left(), cr.bottom(), 1.0, -1.0),
                        (cr.right(), cr.bottom(), -1.0, -1.0),
                    ] {
                        pp.line_segment(
                            [egui::pos2(cx, cy), egui::pos2(cx + dx * hl, cy)],
                            Stroke::new(3.2_f32, acc),
                        );
                        pp.line_segment(
                            [egui::pos2(cx, cy), egui::pos2(cx, cy + dy * hl)],
                            Stroke::new(3.2_f32, acc),
                        );
                    }
                    // 角标文案：画幅名 + 提示（放在框内左上角，底色药丸保证在亮画面上也看得清）
                    let label = format!(
                        "{} 裁剪框 · 拖动移动 · 中心 {:.0}%/{:.0}%",
                        crate::vfx_export::aspect_name(self.vfx.export.aspect),
                        self.vfx.export.crop_cx * 100.0,
                        self.vfx.export.crop_cy * 100.0
                    );
                    let gal = pp.layout_no_wrap(
                        label,
                        FontId::proportional(10.5),
                        Color32::from_rgb(255, 238, 214),
                    );
                    let lr = Rect::from_min_size(
                        cr.left_top() + egui::vec2(8.0, 8.0),
                        gal.size() + egui::vec2(14.0, 7.0),
                    );
                    pp.rect_filled(
                        lr,
                        CornerRadius::same(4),
                        Color32::from_rgba_unmultiplied(20, 14, 9, 210),
                    );
                    pp.rect_stroke(
                        lr,
                        CornerRadius::same(4),
                        Stroke::new(1.0_f32, Colors::alpha(acc, 190)),
                        StrokeKind::Inside,
                    );
                    pp.galley(lr.min + egui::vec2(7.0, 3.5), gal, Color32::WHITE);
                }

                // 第 57 轮：主界面分层（重做；照老K那套「Alt 显示全部层 → 悬停高亮对应层 → 左键孤立 / 右键隐藏 / 右键滑过批量隐藏」）。
                // 自查 §56 的设计问题并全部改掉：
                //  1) 8 个层名标签 + 8 个大矩形框同时堆在视口里遮住特效、重叠层也点不准 → 改成底部一条紧凑层名条；
                //  2) 悬停只亮细边框反馈弱 → 改成按层本体轮廓做红色半透明高亮（扁平层=椭圆/光环，竖向层=柱体）；
                //  3) 顶部提示 + 底部操作条 + 左下长提示三处重复 → 只留底部分层条 + 一行状态提示；
                //  4) 分层模式下 Alt+中键落到平移分支、转不了视角 → 相机块补 Alt+中键旋转与正/顶视图吸附。
                let alt_down = ui.input(|i| i.modifiers.alt);
                let layer_mode = self.vfx.layer_mode || alt_down;
                let show_layer_overlay = layer_mode && !self.vfx.exporting() && crop_rect_now.is_none();
                let active_layer_clips: Vec<usize> = self
                    .vfx
                    .clips
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.active_at(t))
                    .map(|(i, _)| i)
                    .collect();
                let dock_plan = if show_layer_overlay && !active_layer_clips.is_empty() {
                    layer_dock_plan(ui, full, &self.vfx, &active_layer_clips)
                } else {
                    None
                };
                let dock_rect = dock_plan.as_ref().map(|p| p.rect);
                let mut layer_hover_ui: Option<usize> = None;
                let mut layer_hover_btn: Option<LayerDockBtnKind> = None;
                // 第 64 轮：选中层 / 整层的视口 Gizmo（移动 · 右下角缩放 · 顶部圆点旋转）。用于命中判断，画在交互之后。
                let gizmo_targets: Vec<usize> = {
                    let s = self.vfx.selected_list();
                    if !s.is_empty() {
                        s
                    } else {
                        (0..self.vfx.clips.len())
                            .filter(|&i| self.vfx.clips[i].kind == self.vfx.selected)
                            .collect()
                    }
                };
                let gizmo0 = if !show_layer_overlay && crop_rect_now.is_none() && !self.vfx.exporting() {
                    let shapes = crate::vfx_render::vfx_clip_shapes(full, &rc, t, self.vfx.cam);
                    stage_gizmo_for(
                        full,
                        &self.vfx.clips,
                        &shapes,
                        &gizmo_targets,
                        self.vfx.cam,
                    )
                } else {
                    None
                };
                // 视口直接操作：拖拽 = 在地面上移动；滚轮 = 缩放；双击 = 位置归零。
                // 选中了组件片段就只动那一个，没选中就动当前特效的全部片段。
                {
                    let vp = ui.interact(full, ui.id().with("vfx_stage_drag"), egui::Sense::click_and_drag());
                    let cmd = ui.input(|i| i.modifiers.command);
                    let shift = ui.input(|i| i.modifiers.shift);
                    let ctrl = ui.input(|i| i.modifiers.ctrl);
                    let mid_down = ui.input(|i| i.pointer.button_down(egui::PointerButton::Middle));
                    let sec_down = ui.input(|i| i.pointer.button_down(egui::PointerButton::Secondary));
                    let pri_down = ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary));
                    let space_down = ui.input(|i| i.key_down(egui::Key::Space));
                    let hover_pos_now = ui.input(|i| i.pointer.hover_pos());
                    // 第 67 轮 · 主界面视角规则统一（与场景视口同一套，见 viewport_nav.rs）：
                    //   右键拖动 = 自由旋转（不吸附轴向）· 中键 / 空格+左键拖动 = 平移（无边界）
                    //   滚轮 = 推拉远近 · 中键双击 = 复位
                    //   左键点空白 = 不改选中、不拖特效；右键轻点（不拖动）= 打开内容拆分 / 编辑菜单
                    let crop_hover = crop_rect_now.map_or(false, |cr| {
                        hover_pos_now.map_or(false, |hp| cr.contains(hp))
                    });
                    let dock_hover = dock_rect.map_or(false, |dr| {
                        hover_pos_now.map_or(false, |hp| dr.contains(hp))
                    });
                    let crop_active = crop_rect_now.is_some();
                    let nav_delta = ui.input(|i| i.pointer.delta());
                    let canvas_hover = hover_pos_now.map_or(false, |hp| full.contains(hp));
                    let nav_ok = canvas_hover && !crop_hover && !dock_hover && !self.vfx.exporting();
                    // 右键：拖动才开始转视角；轻点（位移 < 4px）在松手时当作右键菜单
                    let rclick_key = egui::Id::new("vfx_vp_rclick_move");
                    let mut rclick_move = ui
                        .data(|d| d.get_temp::<f32>(rclick_key))
                        .unwrap_or(-1.0);
                    if ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary)) {
                        rclick_move = if canvas_hover { 0.0 } else { -1.0 };
                    }
                    if sec_down && rclick_move >= 0.0 {
                        rclick_move += nav_delta.length();
                    }
                    ui.data_mut(|d| d.insert_temp(rclick_key, rclick_move));
                    let right_orbit = sec_down && canvas_hover && rclick_move > 4.0;
                    if let Some(g) = crate::viewport_nav::nav_gesture(
                        right_orbit,
                        mid_down && canvas_hover,
                        space_down && pri_down && canvas_hover,
                        space_down,
                    ) {
                        if nav_ok || right_orbit || mid_down {
                            match g {
                                crate::viewport_nav::NavGesture::Orbit => {
                                    if nav_delta.x != 0.0 || nav_delta.y != 0.0 {
                                        self.vfx.cam_orbiting = true;
                                        let (ny, np) = crate::viewport_nav::orbit_step(
                                            self.vfx.cam.yaw,
                                            self.vfx.cam.pitch,
                                            nav_delta.x,
                                            nav_delta.y,
                                        );
                                        self.vfx.cam.yaw = ny;
                                        self.vfx.cam.pitch = np;
                                    }
                                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                                }
                                crate::viewport_nav::NavGesture::Pan => {
                                    if nav_delta.x != 0.0 || nav_delta.y != 0.0 {
                                        let (dx, dz) = crate::vfx_render::stage_pan_delta(
                                            full,
                                            self.vfx.cam,
                                            nav_delta.x,
                                            nav_delta.y,
                                        );
                                        self.vfx.cam = self.vfx.cam.pan(dx, dz);
                                    }
                                    if space_down && pri_down {
                                        self.vfx.space_used = true;
                                        self.vfx.stage_drag = 0;
                                        self.vfx.stage_drag_start.clear();
                                        self.vfx.drag_before = None;
                                        self.vfx.drag = None;
                                        self.vfx.scrubbing = false;
                                    }
                                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                                }
                            }
                        }
                    }
                    if !sec_down && self.vfx.cam_orbiting {
                        self.vfx.cam_orbiting = false;
                    }
                    if vp.double_clicked_by(egui::PointerButton::Middle) && !self.vfx.cam.is_default() {
                        self.vfx.cam = crate::vfx_render::VfxCam::DEFAULT;
                        self.toast("视角已复位");
                    }
                    // 滚轮：普通滚轮 = 推拉远近；Ctrl+滚轮 = 缩放选中特效；Shift+滚轮 = 旋转选中特效
                    let wheel_now = ui.input(|i| i.smooth_scroll_delta.y);
                    if canvas_hover && !crop_hover && !dock_hover && wheel_now.abs() > 0.01 {
                        if !shift && !ctrl {
                            self.vfx.cam.dist = crate::viewport_nav::wheel_dist(
                                self.vfx.cam.dist,
                                wheel_now,
                                crate::vfx_render::VfxCam::DIST_MIN,
                                crate::vfx_render::VfxCam::DIST_MAX,
                            );
                        }
                    }
                    if crop_hover {
                        ctx.set_cursor_icon(if self.vfx.crop_drag.is_some() {
                            egui::CursorIcon::Grabbing
                        } else {
                            egui::CursorIcon::Grab
                        });
                    }
                    // 视口点选：按下时指针下的组件（没有就沿用当前选中；都没选 = 动当前特效整层）。
                    // 第 64 轮：先判是不是按在 Gizmo 手柄上（右下角方块 = 缩放、顶部圆点 = 旋转）；按手柄不改选中。
                    let mut handle_grab: u8 = 0;
                    // 第 67 轮：只有按在特效本体 / Gizmo 手柄上才拖特效；点空白不选不拖
                    let mut drag_on_effect = false;
                    if vp.drag_started() {
                        self.vfx.stage_drag = 0;
                        self.vfx.stage_drag_start.clear();
                    }
                    if vp.drag_started() && !cmd && !mid_down && !space_down && !sec_down && !show_layer_overlay && self.vfx.crop_drag.is_none() {
                        if let Some(pos) = ui
                            .input(|i| i.pointer.press_origin())
                            .or_else(|| vp.interact_pointer_pos())
                        {
                            let on_scale = gizmo0.map_or(false, |g| pos.distance(g.scale_pos) <= 17.0);
                            let on_rot = gizmo0.map_or(false, |g| pos.distance(g.rot_pos) <= 17.0);
                            if on_scale || on_rot {
                                handle_grab = if on_scale { 2 } else { 3 };
                            } else if crop_active && crop_rect_now.map_or(false, |cr| cr.contains(pos)) {
                                // 第 40 轮：按在裁剪框里 → 拖裁剪框移动取景，不选组件 / 不动特效
                                self.vfx.crop_drag = Some((
                                    self.vfx.export.crop_cx,
                                    self.vfx.export.crop_cy,
                                    pos,
                                ));
                                self.vfx.drag_before = None;
                                self.vfx.drag = None;
                            } else {
                                let cur = self.vfx.selected_clip.filter(|i| *i < self.vfx.clips.len());
                                if let Some((i, _)) =
                                    crate::vfx_render::vfx_pick_clip(full, &rc, t, pos, cur, self.vfx.cam)
                                {
                                    drag_on_effect = true;
                                    if !self.vfx.selected_list().contains(&i) {
                                        self.vfx.select_only(i);
                                    }
                                }
                            }
                        }
                    }
                    let targets: Vec<usize> = if self.vfx.crop_drag.is_some() {
                        Vec::new()
                    } else {
                        let s = self.vfx.selected_list();
                        if !s.is_empty() {
                            s
                        } else {
                            (0..self.vfx.clips.len())
                                .filter(|&i| self.vfx.clips[i].kind == self.vfx.selected)
                                .collect()
                        }
                    };
                    if vp.drag_started() && !mid_down && !space_down && !sec_down && self.vfx.crop_drag.is_none() && !show_layer_overlay && !dock_hover {
                        if handle_grab != 0 {
                            if let Some(g) = gizmo0 {
                                let press = ui
                                    .input(|i| i.pointer.press_origin())
                                    .or_else(|| vp.interact_pointer_pos())
                                    .unwrap_or(g.scale_pos);
                                self.vfx.stage_drag = handle_grab;
                                self.vfx.stage_drag_anchor = g.anchor;
                                self.vfx.stage_drag_dist0 = press.distance(g.anchor).max(10.0);
                                self.vfx.stage_drag_angle0 =
                                    (press.y - g.anchor.y).atan2(press.x - g.anchor.x);
                                self.vfx.stage_drag_start = targets
                                    .iter()
                                    .filter_map(|&i| {
                                        self.vfx
                                            .clips
                                            .get(i)
                                            .map(|c| (i, c.params.scale, c.params.rot))
                                    })
                                    .collect();
                                self.vfx.drag_before = Some(self.vfx.undo_snapshot(
                                    if handle_grab == 2 { "缩放特效" } else { "旋转特效" },
                                ));
                            }
                        } else if drag_on_effect {
                            self.vfx.drag_before = Some(self.vfx.undo_snapshot("移动特效"));
                        }
                    }
                    if vp.dragged() && !mid_down && !space_down && !sec_down && !show_layer_overlay && !dock_hover {
                        if let Some((cx0, cy0, origin)) = self.vfx.crop_drag {
                            if let Some(pos) = vp.interact_pointer_pos() {
                                let dx = (pos.x - origin.x) / full.width().max(1.0);
                                let dy = (pos.y - origin.y) / full.height().max(1.0);
                                self.vfx.export.crop_cx =
                                    crate::vfx_export::VfxExportCfg::clamp_crop(cx0 + dx);
                                self.vfx.export.crop_cy =
                                    crate::vfx_export::VfxExportCfg::clamp_crop(cy0 + dy);
                            }
                        } else if self.vfx.stage_drag == 2 || self.vfx.stage_drag == 3 {
                            if let Some(pos) = vp.interact_pointer_pos() {
                                let anchor = self.vfx.stage_drag_anchor;
                                if self.vfx.stage_drag == 2 {
                                    let d1 = pos.distance(anchor).max(2.0);
                                    let f = (d1 / self.vfx.stage_drag_dist0.max(8.0)).clamp(0.1, 8.0);
                                    for (i, s0, r0) in &self.vfx.stage_drag_start {
                                        if let Some(c) = self.vfx.clips.get_mut(*i) {
                                            c.params.scale = ((*s0 * f).clamp(0.25, 4.0) * 100.0).round() / 100.0;
                                            c.params.rot = *r0;
                                        }
                                    }
                                    if let Some(&(i, _, _)) = self.vfx.stage_drag_start.first() {
                                        if let Some(c) = self.vfx.clips.get(i) {
                                            self.vfx.scale = c.params.scale;
                                        }
                                    }
                                } else {
                                    let a1 = (pos.y - anchor.y).atan2(pos.x - anchor.x);
                                    let mut deg = (a1 - self.vfx.stage_drag_angle0).to_degrees();
                                    if shift {
                                        deg = (deg / 15.0).round() * 15.0;
                                    }
                                    for (i, s0, r0) in &self.vfx.stage_drag_start {
                                        if let Some(c) = self.vfx.clips.get_mut(*i) {
                                            c.params.scale = *s0;
                                            c.params.rot = crate::vfx_render::clamp_rot(*r0 + deg);
                                        }
                                    }
                                    if let Some(&(i, _, _)) = self.vfx.stage_drag_start.first() {
                                        if let Some(c) = self.vfx.clips.get(i) {
                                            self.vfx.rot = c.params.rot;
                                        }
                                    }
                                }
                            }
                        } else if !targets.is_empty() && drag_on_effect {
                            let d = vp.drag_delta();
                            if d.x != 0.0 || d.y != 0.0 {
                                for &i in &targets {
                                    let c = &mut self.vfx.clips[i];
                                    let (wx, wz) = crate::vfx_render::stage_px_to_ground(
                                        full,
                                        self.vfx.cam,
                                        d.x,
                                        d.y,
                                        c.params.ox,
                                        c.params.oz,
                                        c.params.scale,
                                    );
                                    // 两位小数，免得浮点噪声一直累积
                                    c.params.ox = (((c.params.ox + wx).clamp(-5.0, 5.0)) * 100.0).round() / 100.0;
                                    c.params.oz = (((c.params.oz + wz).clamp(-5.0, 5.0)) * 100.0).round() / 100.0;
                                }
                                if let Some(&i) = targets.first() {
                                    let p = self.vfx.clips[i].params;
                                    self.vfx.ox = p.ox;
                                    self.vfx.oz = p.oz;
                                }
                            }
                        }
                    }
                    if vp.drag_stopped() && !mid_down && !sec_down && !show_layer_overlay && !dock_hover {
                        if self.vfx.stage_drag == 2 || self.vfx.stage_drag == 3 {
                            let sd = self.vfx.stage_drag;
                            self.vfx.stage_drag = 0;
                            self.vfx.stage_drag_start.clear();
                            self.vfx.finish_drag();
                            if let Some(&i) = targets.first() {
                                if let Some(c) = self.vfx.clips.get(i) {
                                    if sd == 2 {
                                        self.toast(format!(
                                            "已缩放 {} ×{:.2} · 滚轮也能缩放",
                                            c.layer_name(self.vfx.name_en),
                                            c.params.scale
                                        ));
                                    } else {
                                        self.toast(format!(
                                            "已旋转 {} {:+.0}° · Shift 拖动按 15° 吸附",
                                            c.layer_name(self.vfx.name_en),
                                            c.params.rot
                                        ));
                                    }
                                }
                            }
                        } else if self.vfx.crop_drag.take().is_some() {
                            self.vfx.export.save();
                            self.toast(format!(
                                "裁剪框中心：X {:.0}% · Y {:.0}%（导出只保留框内画面）",
                                self.vfx.export.crop_cx * 100.0,
                                self.vfx.export.crop_cy * 100.0
                            ));
                        } else if self.vfx.drag_before.is_some() {
                            self.vfx.finish_drag();
                            if let Some(&i) = targets.first() {
                                let c = &self.vfx.clips[i];
                                let msg = if targets.len() > 1 {
                                    format!(
                                        "已移动「{}」整层（{} 个组件）到 X {:+.2} m · Z {:+.2} m",
                                        e.display_name(self.vfx.name_en),
                                        targets.len(),
                                        c.params.ox,
                                        c.params.oz
                                    )
                                } else {
                                    format!(
                                        "已移动「{}」到 X {:+.2} m · Z {:+.2} m",
                                        c.layer_name(self.vfx.name_en),
                                        c.params.ox,
                                        c.params.oz
                                    )
                                };
                                self.toast(msg);
                            }
                        }
                    }
                    if vp.hovered() && !space_down {
                        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                        if scroll.abs() > 0.01 && !targets.is_empty() && !crop_hover && !dock_hover && (shift || ctrl) {
                            let before = self.vfx.undo_snapshot(if shift { "旋转特效" } else { "缩放特效" });
                            if shift {
                                // 第 64 轮：Shift + 滚轮 = 旋转选中特效（每格约 6°，不弹提示免得刷屏）
                                for &i in &targets {
                                    let c = &mut self.vfx.clips[i];
                                    c.params.rot = crate::vfx_render::clamp_rot(c.params.rot + scroll * 0.35);
                                }
                                if let Some(&i) = targets.first() {
                                    self.vfx.rot = self.vfx.clips[i].params.rot;
                                }
                            } else {
                                let f = (scroll * 0.0022).exp();
                                for &i in &targets {
                                    let c = &mut self.vfx.clips[i];
                                    let ns = (c.params.scale * f).clamp(0.25, 4.0);
                                    c.params.scale = (ns * 100.0).round() / 100.0;
                                }
                                if let Some(&i) = targets.first() {
                                    self.vfx.scale = self.vfx.clips[i].params.scale;
                                }
                            }
                            self.vfx.push_param_undo(before);
                        }
                        // 双击：位置 / 缩放 / 旋转复位（双击事件走时间线输入也可以，这里只接管视口）
                        let dbl_on_clip = vp.interact_pointer_pos().map_or(false, |pos| {
                            let cur = self.vfx.selected_clip.filter(|i| *i < self.vfx.clips.len());
                            crate::vfx_render::vfx_pick_clip(full, &rc, t, pos, cur, self.vfx.cam).is_some()
                        });
                        if vp.double_clicked() && dbl_on_clip && !targets.is_empty() && !crop_hover && !dock_hover && !show_layer_overlay {
                            let before = self.vfx.undo_snapshot("复位位置与大小");
                            for &i in &targets {
                                let c = &mut self.vfx.clips[i];
                                c.params.ox = 0.0;
                                c.params.oz = 0.0;
                                c.params.scale = 1.0;
                                c.params.rot = 0.0;
                            }
                            self.vfx.ox = 0.0;
                            self.vfx.oz = 0.0;
                            self.vfx.scale = 1.0;
                            self.vfx.rot = 0.0;
                            self.vfx.commit_undo(Some(before));
                            self.toast("已复位：位置回到中心 · 大小 1× · 旋转 0°");
                        }
                    }
                    // 第 67 轮 · 右键轻点（不是右键拖动转视角）：打开该组件的内容拆分 / 编辑菜单
                    if !show_layer_overlay
                        && self.vfx.crop_drag.is_none()
                        && !crop_hover
                        && !dock_hover
                        && rclick_move >= 0.0
                        && rclick_move <= 4.0
                        && ui.input(|i| i.pointer.button_released(egui::PointerButton::Secondary))
                    {
                        if let Some(pos) = hover_pos_now {
                            let cur = self.vfx.selected_clip.filter(|i| *i < self.vfx.clips.len());
                            let hit = crate::vfx_render::vfx_pick_clip(full, &rc, t, pos, cur, self.vfx.cam)
                                .map(|(i, _)| i);
                            if let Some(i) = hit {
                                if !self.vfx.selected_list().contains(&i) {
                                    self.vfx.select_only(i);
                                }
                            }
                            let title = match hit.and_then(|i| self.vfx.clips.get(i)) {
                                Some(c) => format!(
                                    "组件 · {} · 内容拆分与编辑",
                                    c.layer_name(self.vfx.name_en)
                                ),
                                None => format!(
                                    "内容拆分 · {}",
                                    e.display_name(self.vfx.name_en)
                                ),
                            };
                            let items = self.vfx.viewport_menu_items(hit);
                            self.ctx_menu.open_at(pos, title, items);
                        }
                    }
                    // 第 57 轮：主界面「分层」交互（老K式底部层条）——
                    // 悬停层名 / 层体 → 红色高亮对应层；左键点层名 / 层体 = 选中并孤立；
                    // 右键点层名 = 隐藏 / 显示；按住右键滑过多层 = 批量隐藏；点空白 = 恢复全部。
                    if show_layer_overlay && !crop_hover && !self.vfx.exporting() {
                        // 悬停先看底部层条（精确），不在层条上再看视口里鼠标下是哪层
                        if let Some(pos) = hover_pos_now {
                            if let Some(dp) = dock_plan.as_ref() {
                                if let Some(b) = dp.buttons.iter().find(|b| b.rect.contains(pos)) {
                                    layer_hover_btn = Some(b.kind);
                                }
                                if let Some(ch) =
                                    dp.chips.iter().rev().find(|c| c.rect.contains(pos))
                                {
                                    layer_hover_ui = Some(ch.clip);
                                }
                            }
                            if layer_hover_ui.is_none()
                                && layer_hover_btn.is_none()
                                && !dock_hover
                                && full.contains(pos)
                                && !mid_down
                                && !vp.dragged()
                                && !self.vfx.cam_orbiting
                            {
                                layer_hover_ui = crate::vfx_render::vfx_pick_layer_any(
                                    full,
                                    &rc,
                                    t,
                                    pos,
                                    self.vfx.cam,
                                )
                                .map(|(i, _)| i);
                            }
                        }
                        // 左键：层条按钮 / 层名 / 视口层体 / 空白
                        if vp.clicked() && !vp.double_clicked() && !space_down {
                            if let Some(pos) = vp.interact_pointer_pos() {
                                let btn_kind = dock_plan.as_ref().and_then(|dp| {
                                    dp.buttons
                                        .iter()
                                        .find(|b| b.rect.contains(pos))
                                        .map(|b| b.kind)
                                });
                                let chip_clip = dock_plan.as_ref().and_then(|dp| {
                                    dp.chips
                                        .iter()
                                        .rev()
                                        .find(|c| c.rect.contains(pos))
                                        .map(|c| c.clip)
                                });
                                if let Some(kind) = btn_kind {
                                    match kind {
                                        LayerDockBtnKind::Split => {
                                            match self.vfx.split_selected() {
                                                Ok(m) => self.toast(m),
                                                Err(e) => self.toast(format!("没切成：{e}")),
                                            }
                                        }
                                        LayerDockBtnKind::Hide => {
                                            if let Some(i) = self.vfx.selected_clip {
                                                if let Some(c) = self.vfx.clips.get(i) {
                                                    let (k, l, name) = (
                                                        c.kind,
                                                        c.layer,
                                                        c.layer_name(self.vfx.name_en).to_string(),
                                                    );
                                                    let hide = self.vfx.toggle_layer_hidden(k, l);
                                                    self.toast(if hide {
                                                        format!("已隐藏「{name}」· 再点「显示」或右键层名恢复")
                                                    } else {
                                                        format!("已显示「{name}」")
                                                    });
                                                }
                                            }
                                        }
                                        LayerDockBtnKind::ShowAll => {
                                            if self.vfx.clear_layer_view_filter() {
                                                self.toast("已恢复显示全部组件");
                                            }
                                        }
                                        LayerDockBtnKind::Exit => {
                                            self.vfx.layer_mode = false;
                                            self.vfx.clear_layer_view_filter();
                                            self.toast("已退出分层 · 显示全部组件");
                                        }
                                    }
                                } else if let Some(i) = chip_clip.or_else(|| {
                                    if dock_hover { None } else { layer_hover_ui }
                                }) {
                                    let info = self.vfx.clips.get(i).map(|c| {
                                        (c.kind, c.layer, c.layer_name(self.vfx.name_en).to_string())
                                    });
                                    if let Some((k, l, name)) = info {
                                        // 第 64 轮：孤立图层时，如果播放头不在这一层的时间范围内，自动放到片段中点并暂停；
                                        // 这样紧接着按 S / 点「切开」一定切得动，不会报「播放头不在片段内部」。
                                        if let Some(c) = self.vfx.clips.get(i) {
                                            let cs = c.start;
                                            let ce = c.start + c.dur;
                                            if self.vfx.time <= cs + 0.04 || self.vfx.time >= ce - 0.04 {
                                                self.vfx.time = cs + c.dur * 0.5;
                                            }
                                        }
                                        self.vfx.playing = false;
                                        self.vfx.select_only(i);
                                        self.vfx.isolate_layer_only(k, l);
                                        self.toast(format!(
                                            "仅看「{name}」· 播放头已对准 · 按 S 或点「切开 (S)」· 右键层名隐藏"
                                        ));
                                    }
                                } else if !dock_hover {
                                    // 第 67 轮：点空白不改选中、不退出孤立；要恢复请点「显示全部」/ 退出分层
                                }
                            }
                        }
                        // 右键：按下即切换隐藏 / 显示；按住滑过其他层 = 批量隐藏（老K同款）
                        let r_down =
                            ui.input(|i| i.pointer.button_down(egui::PointerButton::Secondary));
                        let r_pressed =
                            ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary));
                        if r_down {
                            if let Some(pos) = hover_pos_now.or_else(|| vp.interact_pointer_pos()) {
                                let chip_clip = dock_plan.as_ref().and_then(|dp| {
                                    dp.chips
                                        .iter()
                                        .rev()
                                        .find(|c| c.rect.contains(pos))
                                        .map(|c| c.clip)
                                });
                                if let Some(i) = chip_clip {
                                    let info = self.vfx.clips.get(i).map(|c| {
                                        (c.kind, c.layer, c.layer_name(self.vfx.name_en).to_string())
                                    });
                                    if let Some((k, l, name)) = info {
                                        if r_pressed {
                                            let hide = self.vfx.toggle_layer_hidden(k, l);
                                            self.vfx.hide_drag_last = Some(i);
                                            self.toast(if hide {
                                                format!("已隐藏「{name}」· 再点右键显示")
                                            } else {
                                                format!("已显示「{name}」")
                                            });
                                        } else if self.vfx.hide_drag_last != Some(i)
                                            && self.vfx.set_layer_hidden(k, l, true)
                                        {
                                            self.vfx.hide_drag_last = Some(i);
                                            self.toast(format!(
                                                "已隐藏「{name}」· 右键滑过多层可连续隐藏"
                                            ));
                                        }
                                    }
                                }
                            }
                        } else if self.vfx.hide_drag_last.take().is_some() {
                            // 松开右键：结束本次批量隐藏
                        }
                        if layer_hover_ui.is_some() || layer_hover_btn.is_some() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                    }
                    // 视口点选组件：点哪个选中哪个；同一处再点一次在重叠组件间轮换；点空白取消选中；Ctrl+点 增减
                    if vp.clicked() && !vp.double_clicked() && !crop_hover && !show_layer_overlay && !space_down {
                        if let Some(pos) = vp.interact_pointer_pos() {
                            let cur = self.vfx.selected_clip.filter(|i| *i < self.vfx.clips.len());
                            match crate::vfx_render::vfx_pick_clip(full, &rc, t, pos, cur, self.vfx.cam) {
                                Some((i, _)) => {
                                    if cmd {
                                        self.vfx.toggle_select(i);
                                    } else {
                                        let (name, same) = {
                                            let c = &self.vfx.clips[i];
                                            (
                                                c.layer_name(self.vfx.name_en),
                                                self.vfx
                                                    .clips
                                                    .iter()
                                                    .filter(|x| x.kind == c.kind && x.layer == c.layer)
                                                    .count(),
                                            )
                                        };
                                        self.vfx.select_only(i);
                                        if same > 1 {
                                            self.toast(format!(
                                                "已选中「{name}」（{} 处同名 · 再点一下轮换）",
                                                same
                                            ));
                                        } else {
                                            self.toast(format!("已选中「{name}」"));
                                        }
                                    }
                                }
                                None => {
                                    // 第 67 轮：点空白不改选中（方便空区域起手调视角 / 空格拖动）
                                }
                            }
                        }
                    }
                    // 悬停高亮（普通模式）：指针下能点中的组件描一圈 + 名字小标签（画在视口最上层）
                    if vp.hovered() && !vp.dragged() && !crop_hover && !show_layer_overlay && !space_down {
                        if let Some(pos) = vp.hover_pos() {
                            let cur = self.vfx.selected_clip.filter(|i| *i < self.vfx.clips.len());
                            if let Some((i, r)) =
                                crate::vfx_render::vfx_pick_clip(full, &rc, t, pos, cur, self.vfx.cam)
                            {
                                if let Some(c) = self.vfx.clips.get(i) {
                                    let pp = ui.painter_at(full);
                                    let acc = theme.colors.accent;
                                    pp.rect_stroke(
                                        r,
                                        CornerRadius::same(6),
                                        Stroke::new(1.4_f32, Colors::alpha(acc, 220)),
                                        StrokeKind::Inside,
                                    );
                                    let galley = pp.layout_no_wrap(
                                        c.layer_name(self.vfx.name_en).to_string(),
                                        FontId::proportional(10.5),
                                        Color32::from_rgb(26, 15, 7),
                                    );
                                    let lr = Rect::from_min_size(
                                        egui::pos2(
                                            r.left() + 4.0,
                                            (r.top() - galley.size().y - 4.0).max(full.top() + 2.0),
                                        ),
                                        galley.size() + egui::vec2(10.0, 4.0),
                                    );
                                    pp.rect_filled(lr, CornerRadius::same(4), acc);
                                    pp.galley(
                                        lr.min + egui::vec2(5.0, 2.0),
                                        galley,
                                        Color32::from_rgb(26, 15, 7),
                                    );
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                            }
                        }
                    }
                    // Gizmo 手柄的鼠标指针优先级最高：右下角缩放 / 顶部圆点旋转 / 框内移动；空格按住时显示抓取手。
                    if space_down && !mid_down && vp.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::Grab);
                    } else if !show_layer_overlay && !crop_hover && !dock_hover && vp.hovered() {
                        if let (Some(g), Some(hp)) = (gizmo0, hover_pos_now) {
                            if hp.distance(g.scale_pos) <= 17.0 {
                                ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
                            } else if hp.distance(g.rot_pos) <= 17.0 {
                                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                            } else if self.vfx.stage_drag == 0 && g.rect.contains(hp) && !vp.dragged() {
                                ctx.set_cursor_icon(egui::CursorIcon::Grab);
                            }
                        }
                    }
                }

                // 第 64 轮：视口 Gizmo —— 选中层 / 整层包一个轻量取景框：框内拖动=移动，右下角方块=缩放，顶部圆点=旋转。
                // 不挡特效本体：只画四个角括号 + 两个手柄，不画完整矩形边。
                if !show_layer_overlay && crop_rect_now.is_none() && !self.vfx.exporting() {
                    let shapes = crate::vfx_render::vfx_clip_shapes(full, &rc, t, self.vfx.cam);
                    if let Some(g) = stage_gizmo_for(
                        full,
                        &self.vfx.clips,
                        &shapes,
                        &gizmo_targets,
                        self.vfx.cam,
                    ) {
                        let pp = ui.painter_at(full);
                        let acc = theme.colors.accent;
                        let edge = Colors::alpha(acc, 190);
                        let dark = Color32::from_rgba_unmultiplied(15, 18, 24, 225);
                        let r = g.rect;
                        let k = 12.0_f32;
                        let sw = Stroke::new(1.8_f32, edge);
                        for (corner, dx, dy) in [
                            (r.left_top(), 1.0, 1.0),
                            (r.right_top(), -1.0, 1.0),
                            (r.left_bottom(), 1.0, -1.0),
                        ] {
                            pp.line_segment(
                                [corner, corner + egui::vec2(k * dx, 0.0)],
                                sw,
                            );
                            pp.line_segment(
                                [corner, corner + egui::vec2(0.0, k * dy)],
                                sw,
                            );
                        }
                        // 右下角：缩放方块
                        pp.rect_filled(
                            Rect::from_center_size(g.scale_pos, egui::vec2(13.0, 13.0)),
                            CornerRadius::same(3),
                            dark,
                        );
                        pp.rect_filled(
                            Rect::from_center_size(g.scale_pos, egui::vec2(8.5, 8.5)),
                            CornerRadius::same(2),
                            acc,
                        );
                        pp.text(
                            g.scale_pos + egui::vec2(8.0, 7.0),
                            Align2::LEFT_TOP,
                            "缩放",
                            FontId::proportional(9.5),
                            edge,
                        );
                        // 顶部：旋转圆点（连线到框顶）
                        if g.rot_pos.y < r.top() - 2.0 {
                            pp.line_segment(
                                [
                                    egui::pos2(r.center().x, r.top()),
                                    egui::pos2(g.rot_pos.x, g.rot_pos.y + 6.5),
                                ],
                                Stroke::new(1.4_f32, edge),
                            );
                        }
                        pp.circle_filled(g.rot_pos, 7.0, dark);
                        pp.circle_stroke(g.rot_pos, 6.4, Stroke::new(1.6_f32, acc));
                        pp.text(
                            g.rot_pos + egui::vec2(9.0, 0.0),
                            Align2::LEFT_CENTER,
                            "旋转",
                            FontId::proportional(9.5),
                            edge,
                        );
                        // 拖拽中在锚点画一个小十字，清楚知道绕哪里转 / 往哪缩放
                        if self.vfx.stage_drag == 2 || self.vfx.stage_drag == 3 {
                            let a = g.anchor;
                            pp.circle_stroke(a, 5.0, Stroke::new(1.2_f32, edge));
                            pp.line_segment(
                                [egui::pos2(a.x - 8.0, a.y), egui::pos2(a.x + 8.0, a.y)],
                                Stroke::new(1.0_f32, edge),
                            );
                            pp.line_segment(
                                [egui::pos2(a.x, a.y - 8.0), egui::pos2(a.x, a.y + 8.0)],
                                Stroke::new(1.0_f32, edge),
                            );
                        }
                    }
                }

                // 第 57 轮：分层轮廓 + 红色本体高亮 + 底部层名条（画在特效之上、标题与提示之下）
                if show_layer_overlay && !self.vfx.exporting() {
                    let pp = ui.painter_at(full);
                    let shapes = crate::vfx_render::vfx_clip_shapes(full, &rc, t, self.vfx.cam);
                    let clip_name_of = |i: usize| -> String {
                        self.vfx
                            .clips
                            .get(i)
                            .map(|c| c.layer_name(self.vfx.name_en).to_string())
                            .unwrap_or_default()
                    };
                    // 默认不画每层的淡轮廓：火焰这类竖向层有 5 层几乎重叠的大柱体，
                    // 叠起来会变成一坨很亮的红色「假高亮」，看着像一直悬停着。视口只保留
                    // 悬停层的红色本体高亮（最强）与选中/孤立层的淡红描边，其余交给底部层名条。
                    // 选中 / 孤立的层：淡红描一次；悬停的层：最上层红色本体高亮（照老K）
                    if let Some(i) = self.vfx.selected_clip {
                        if layer_hover_ui != Some(i) {
                            if let Some((_, sh)) = shapes.iter().find(|(k, _)| *k == i) {
                                paint_layer_silhouette(&pp, sh, &clip_name_of(i), 1);
                            }
                        }
                    }
                    if let Some(i) = layer_hover_ui {
                        if let Some((_, sh)) = shapes.iter().find(|(k, _)| *k == i) {
                            paint_layer_silhouette(&pp, sh, &clip_name_of(i), 2);
                        }
                    }
                    if let Some(dp) = dock_plan.as_ref() {
                        paint_layer_dock(&pp, theme, dp, &self.vfx, layer_hover_ui, layer_hover_btn);
                    }
                }

                {
                    let p = ui.painter_at(full);
                    // 第 37 轮：导出进行中隐藏视口里的标题 / 操作提示文字，截出来的画面干净
                    // 第 40 轮：画幅裁剪框显示时同样收起标题与底部提示，避免和裁剪文案药丸重叠
                    let hide_vp_text = self.vfx.exporting()
                        || (self.vfx.export.open && self.vfx.export.aspect != 0);
                    if !hide_vp_text {
                    let sel_clip = self.vfx.selected_clip.and_then(|i| self.vfx.clips.get(i)).cloned();
                    let title = match &sel_clip {
                        Some(c) => format!(
                            "{} · 图层「{}」",
                            e.display_name(self.vfx.name_en),
                            c.layer_name(self.vfx.name_en)
                        ),
                        None => e.display_name(self.vfx.name_en).to_string(),
                    };
                    let view_label_now = match self.vfx.cam.view_axis() {
                        Some(a) => a.zh(),
                        None => {
                            if self.vfx.cam.is_default() {
                                "斜视"
                            } else {
                                "自由"
                            }
                        }
                    };
                    let sub = format!(
                        "{} 层 · {:.2} s · 视角 {} {:.0}° / {:.0}°",
                        rc.len(),
                        self.vfx.timeline_duration(),
                        view_label_now,
                        self.vfx.cam.yaw,
                        self.vfx.cam.pitch
                    );
                    // 第 58 轮：左上标题 / 副标题加半透明深色底，亮天空和网格上也清晰可读。
                    let g_title = p.layout_no_wrap(title, FontId::proportional(12.0), theme.colors.text_1);
                    let g_sub = p.layout_no_wrap(sub, FontId::proportional(10.5), theme.colors.text_3);
                    let bg_w = g_title.size().x.max(g_sub.size().x) + 18.0;
                    let bg_h = g_title.size().y + g_sub.size().y + 13.0;
                    let bg_rect = Rect::from_min_size(
                        full.left_top() + egui::vec2(8.0, 7.0),
                        egui::vec2(bg_w, bg_h),
                    );
                    p.rect_filled(bg_rect, egui::CornerRadius::same(7), Color32::from_rgba_unmultiplied(0x12, 0x10, 0x0E, 176));
                    p.rect_stroke(
                        bg_rect,
                        egui::CornerRadius::same(7),
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 18)),
                        egui::StrokeKind::Inside,
                    );
                    p.galley(bg_rect.min + egui::vec2(9.0, 6.0), g_title, theme.colors.text_1);
                    p.galley(bg_rect.min + egui::vec2(9.0, 8.0 + 15.0), g_sub, theme.colors.text_3);
                    // 第 58 轮：底部提示加半透明胶囊底；
                    // 第 70 轮：长操作提示收进「? 视角操作」悬停，不再常驻占画面底部。
                    if !show_layer_overlay {
                        let hint = "? 视角操作";
                        let g_hint = p.layout_no_wrap(
                            hint.to_string(),
                            FontId::proportional(10.5),
                            theme.colors.text_2,
                        );
                        let hw = g_hint.size().x + 18.0;
                        let hh = g_hint.size().y + 10.0;
                        let hr = Rect::from_min_size(
                            egui::pos2(full.left() + 8.0, full.bottom() - hh - 7.0),
                            egui::vec2(hw, hh),
                        );
                        p.rect_filled(hr, egui::CornerRadius::same(9), Color32::from_rgba_unmultiplied(0x12, 0x10, 0x0E, 176));
                        p.rect_stroke(
                            hr,
                            egui::CornerRadius::same(9),
                            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
                            egui::StrokeKind::Inside,
                        );
                        p.galley(hr.min + egui::vec2(9.0, 5.0), g_hint, theme.colors.text_2);
                        let _ = ui
                            .interact(hr, ui.id().with("vfx_view_help_pill"), Sense::hover())
                            .on_hover_text(
                                "视角操作（三工作区统一）：\n· 右键拖动：旋转视角（不吸附轴向）\n· 中键 或 空格 + 左键拖动：平移（无边界）\n· 滚轮：推拉远近（0.35–300 m）\n· 中键双击 或右上「复位」：回到默认斜视\n· 点空白不改选中；右键点特效 = 内容拆分 / 编辑",
                            );
                    }
                    if self.vfx.clips.is_empty() {
                        // 第 52 轮：空提示挪到底部操作提示上方居中 + 半透明药丸底，不再压在人物胸口
                        let msg = "时间线为空 · 从左栏点一个组件加到播放头";
                        let gal = p.layout_no_wrap(msg.to_string(), FontId::proportional(12.5), theme.colors.text_2);
                        let sz = gal.size();
                        let center = egui::pos2(full.center().x, full.bottom() - 56.0);
                        let pill = Rect::from_center_size(center, egui::vec2(sz.x + 28.0, sz.y + 14.0));
                        p.rect_filled(
                            pill,
                            egui::CornerRadius::same(9),
                            Color32::from_rgba_unmultiplied(0x12, 0x10, 0x0E, 196),
                        );
                        p.rect_stroke(
                            pill,
                            egui::CornerRadius::same(9),
                            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
                            egui::StrokeKind::Inside,
                        );
                        p.galley(center - sz * 0.5, gal, theme.colors.text_2);
                    }
                    if self.zen {
                        p.text(
                            full.right_top() + egui::vec2(-14.0, 12.0),
                            Align2::RIGHT_TOP,
                            "专注模式 · Tab 退出",
                            FontId::proportional(11.0),
                            theme.colors.text_3,
                        );
                    }
                    } // !exporting：导出时不画标题 / 提示 / 空时间线文案
                }

                // 第 70 轮：左下角 XYZ 方向指示（随相机姿态实时转，与场景 / 动画同一套坐标）
                if !self.vfx.exporting() {
                    let p = ui.painter_at(full);
                    let c = egui::pos2(full.left() + 40.0, full.bottom() - 74.0);
                    p.circle_filled(c, 27.0, Color32::from_rgba_unmultiplied(0x12, 0x10, 0x0E, 170));
                    p.circle_stroke(
                        c,
                        27.0,
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 28)),
                    );
                    let yaw = self.vfx.cam.yaw.to_radians();
                    let pitch = self.vfx.cam.pitch.to_radians();
                    let (sy, cyw) = yaw.sin_cos();
                    let (sp, cp) = pitch.sin_cos();
                    let axes = [
                        ("X", egui::vec2(cyw, -sy * sp), Color32::from_rgb(255, 108, 102)),
                        ("Y", egui::vec2(0.0, -cp), Color32::from_rgb(118, 232, 138)),
                        ("Z", egui::vec2(-sy, -cyw * sp), Color32::from_rgb(112, 178, 255)),
                    ];
                    for (label, v, col) in axes {
                        let len = v.length();
                        if len < 0.16 {
                            p.circle_filled(c, 3.4, col);
                            p.text(
                                c + egui::vec2(8.0, -9.0),
                                Align2::LEFT_CENTER,
                                label,
                                FontId::proportional(9.5),
                                col,
                            );
                        } else {
                            let dir = v / len;
                            let end = c + dir * (7.0 + 13.0 * len.min(1.0));
                            p.line_segment(
                                [c + dir * 4.0, end],
                                Stroke::new(2.2_f32, col),
                            );
                            p.circle_filled(end, 2.4, col);
                            p.text(
                                end + dir * 8.0,
                                Align2::CENTER_CENTER,
                                label,
                                FontId::proportional(9.5),
                                col,
                            );
                        }
                    }
                }

                // 视口内悬浮玻璃条（白名单）：舞台切换 / 视角预设 / 分层（导出时隐藏，别截进画面）
                let mut picked_stage: Option<usize> = None;
                let mut cycle_view = false;
                let mut zoom_in = false;
                let mut zoom_out = false;
                let mut reset_view = false;
                let mut open_model_dialog = false;
                let mut content_menu_pos: Option<egui::Pos2> = None;
                let mut restore_filter_clicked = false;
                let content_cropped = self.vfx.selected_content_cropped();
                let content_crop_lbl = self
                    .vfx
                    .selected_uv_crop()
                    .map(VfxState::crop_label)
                    .unwrap_or_else(|| "整张".to_string());
                let stage_name = STAGE_NAMES[self.vfx.stage];
                let view_chip_label = match self.vfx.cam.view_axis() {
                    Some(a) => a.zh(),
                    None => {
                        if self.vfx.cam.is_default() {
                            "斜视"
                        } else {
                            "自由"
                        }
                    }
                };
                if !self.vfx.exporting() {
                    let mut tb = ui.new_child(
                        UiBuilder::new()
                            .max_rect(full.shrink(8.0))
                            .layout(Layout::right_to_left(Align::TOP)),
                    );
                    ui_kit::glass::glass_show(&mut tb, theme, ui_kit::glass::glass_bar_frame(theme), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let content_resp = w::chip(ui, theme, &format!("内容拆分：{} ▼", content_crop_lbl), content_cropped)
                                .on_hover_text(
                                    "把当前特效 / 选中组件的材质切掉一半，只留左/右/上/下半（不拉伸）：\n· 也可以直接在预览里 右键点特效 打开同一套菜单\n· 右栏「位置与大小」卡也有同样四个按钮\n· 「还原整张」恢复完整材质",
                                );
                            if content_resp.clicked() {
                                let r = content_resp.rect;
                                content_menu_pos = Some(egui::pos2(r.left(), r.bottom() + 6.0));
                            }
                            egui::ComboBox::from_id_salt("vfx_stage_pick")
                                .selected_text(
                                    egui::RichText::new(format!("舞台：{}", stage_name))
                                        .size(12.0)
                                        .color(if self.vfx.stage == 4 {
                                            theme.colors.accent
                                        } else {
                                            theme.colors.text_2
                                        }),
                                )
                                .width(92.0)
                                .show_ui(ui, |ui| {
                                    for (i, name) in STAGE_NAMES.iter().enumerate() {
                                        if ui.selectable_label(self.vfx.stage == i, *name).clicked() {
                                            picked_stage = Some(i);
                                        }
                                    }
                                })
                                .response
                                .on_hover_text("选择预览舞台：\n· 空舞台：什么都不画，只留特效与地面网格\n· 半透明：30% 透明球体，看清位置又不挡特效\n· 自定义：用你导入的 .glb / .obj 模型替换内置人物");
                            if w::chip(ui, theme, "导入模型…", false)
                                .on_hover_text("导入 .glb 或 .obj 模型替换预览舞台里的建模（自动缩放到 1.85 m、脚底贴地）")
                                .clicked()
                            {
                                open_model_dialog = true;
                            }
                            if self.vfx.has_layer_view_filter()
                                && w::chip(ui, theme, "显示全部组件", true)
                                    .on_hover_text("恢复被隐藏 / 只保留单个组件前的全部图层（也可以按 Esc）")
                                    .clicked()
                            {
                                restore_filter_clicked = true;
                            }
                            if w::chip(ui, theme, if self.vfx.layer_mode { "分层：开" } else { "分层：Alt" }, self.vfx.layer_mode)
                                .on_hover_text(
                                    "主界面直接拆层：\n· 按住 Alt 或打开此开关：底部出现层名条\n· 悬停层名或层体：高亮那一层\n· 左键点层名 / 层体：选中并孤立该层\n· 右键点层名：隐藏 / 显示（按住右键滑过可批量隐藏）\n· 选中后底部出现「切开 (S) / 隐藏」；Esc 退出\n· 视角与主界面同一套：右键拖动旋转 · 中键/空格+左键拖动平移 · 滚轮缩放",
                                )
                                .clicked()
                            {
                                self.vfx.layer_mode = !self.vfx.layer_mode;
                                if !self.vfx.layer_mode {
                                    self.vfx.clear_layer_view_filter();
                                    self.toast("已退出分层 · 显示全部图层");
                                } else {
                                    self.toast("分层已开：悬停高亮 · 左键孤立 · 右键隐藏 · 选中后 S 切开");
                                }
                            }
                            if w::chip(ui, theme, &format!("视角：{} ▼", view_chip_label), false)
                                .on_hover_text(
                                    "点击切换预设视角：斜视 → 正视图 → 顶视图 → 侧视图\n· 右键拖动：自由旋转（不吸附轴向）\n· 中键 或 空格+左键拖动：平移（无边界）\n· 滚轮：推拉远近（0.35–300 m）· 中键双击：复位",
                                )
                                .clicked()
                            {
                                cycle_view = true;
                            }
                            if w::chip(ui, theme, "复位", false)
                                .on_hover_text("视角复位到默认斜视（也可以双击鼠标中键）")
                                .clicked()
                            {
                                reset_view = true;
                            }
                            if w::chip(ui, theme, "＋", false)
                                .on_hover_text(format!("拉近视野（当前 {:.2} m，滚轮也可以）", self.vfx.cam.dist))
                                .clicked()
                            {
                                zoom_in = true;
                            }
                            if w::chip(ui, theme, "－", false)
                                .on_hover_text(format!("拉远视野（当前 {:.2} m，滚轮也可以）", self.vfx.cam.dist))
                                .clicked()
                            {
                                zoom_out = true;
                            }
                        });
                    });
                }
                if restore_filter_clicked && self.vfx.clear_layer_view_filter() {
                    self.toast("已恢复显示全部组件");
                }
                if zoom_in {
                    self.vfx.cam.dist = (self.vfx.cam.dist * 0.85)
                        .clamp(crate::vfx_render::VfxCam::DIST_MIN, crate::vfx_render::VfxCam::DIST_MAX);
                    self.toast(format!("视野 {:.2} m（拉近）", self.vfx.cam.dist));
                }
                if zoom_out {
                    self.vfx.cam.dist = (self.vfx.cam.dist / 0.85)
                        .clamp(crate::vfx_render::VfxCam::DIST_MIN, crate::vfx_render::VfxCam::DIST_MAX);
                    self.toast(format!("视野 {:.2} m（拉远）", self.vfx.cam.dist));
                }
                if reset_view {
                    self.vfx.cam = crate::vfx_render::VfxCam::DEFAULT;
                    self.toast("视角已复位（默认斜视）");
                }
                if cycle_view {
                    let cur_axis = self.vfx.cam.view_axis();
                    let (next_cam, msg) = match cur_axis {
                        Some(crate::vfx_render::VfxAxis::Front) => (
                            self.vfx.cam.preset_top(),
                            "视角：顶视图 · 从正上方看地面互动",
                        ),
                        Some(crate::vfx_render::VfxAxis::Top) => {
                            (self.vfx.cam.preset_side(), "视角：侧视图")
                        }
                        Some(_) => (crate::vfx_render::VfxCam::DEFAULT, "视角：斜视（默认）"),
                        None => (self.vfx.cam.preset_front(), "视角：正视图 · 水平看舞台"),
                    };
                    self.vfx.cam = next_cam;
                    self.toast(msg);
                }
                if let Some(stage) = picked_stage {
                    self.vfx.stage = stage;
                    if self.vfx.stage == 4 {
                        if let Some((name, _)) = crate::stage_actor::custom_model_info() {
                            self.toast(format!("预览舞台：自定义 · {}", name));
                        } else {
                            // 还没导入过模型：直接弹导入窗，导完自动进自定义舞台
                            open_model_dialog = true;
                            self.toast("预览舞台：自定义 · 请先导入 .glb / .obj 模型");
                        }
                    } else {
                        self.toast(format!("预览舞台：{}", STAGE_NAMES[self.vfx.stage]));
                    }
                }
                if open_model_dialog {
                    self.vfx.model_dialog_open = true;
                    self.vfx.model_dialog_error = None;
                    if self.vfx.model_dialog_input.trim().is_empty() {
                        self.vfx.model_dialog_input = self.vfx.stage_model_path.clone();
                    }
                }
                if let Some(pos) = content_menu_pos {
                    let title = format!(
                        "内容拆分 · {}",
                        self.vfx.current().display_name(self.vfx.name_en)
                    );
                    let items = self.vfx.viewport_menu_items(None);
                    self.ctx_menu.open_at(pos, title, items);
                }
            });
        if let Some(msg) = self.vfx.show_model_dialog(ctx, theme) {
            self.toast(msg);
        }
        if let Some(msg) = self.vfx.show_tex_dialog(ctx, theme) {
            self.toast(msg);
        }
    }
}

// ── 第 57 轮：主界面分层（老K式底部层条 + 层本体高亮） ──────────────
const LAYER_DOTS: [[u8; 3]; 8] = [
    [255, 152, 78],
    [255, 99, 99],
    [255, 214, 102],
    [120, 210, 255],
    [160, 235, 140],
    [198, 150, 255],
    [255, 130, 200],
    [150, 165, 255],
];

/// 第 64 轮：特效视口 Gizmo——把选中层（或整层）包成屏幕矩形，右下角方块 = 缩放、顶部圆点 = 旋转、中间拖动 = 移动。
#[derive(Clone, Copy)]
struct StageGizmo {
    rect: egui::Rect,
    anchor: egui::Pos2,
    scale_pos: egui::Pos2,
    rot_pos: egui::Pos2,
}

/// 根据当前帧的层形状算 Gizmo。`targets` 是 `self.vfx.clips` 下标。
fn stage_gizmo_for(
    full: egui::Rect,
    clips: &[VfxClip],
    shapes: &[(usize, crate::vfx_render::LayerShape)],
    targets: &[usize],
    cam: crate::vfx_render::VfxCam,
) -> Option<StageGizmo> {
    if targets.is_empty() || shapes.is_empty() {
        return None;
    }
    let safe = full.shrink(34.0);
    let mut acc: Option<egui::Rect> = None;
    for (i, s) in shapes {
        if !targets.contains(i) {
            continue;
        }
        let r = if s.flat {
            egui::Rect::from_center_size(
                s.cpt,
                egui::vec2((s.rx * 2.0).max(46.0), (s.ry * 2.0).max(34.0)),
            )
        } else if s.external {
            s.rect
        } else {
            egui::Rect::from_min_max(
                egui::pos2(s.cpt.x - s.rx, s.top.y.min(s.cpt.y)),
                egui::pos2(s.cpt.x + s.rx, (s.cpt.y + s.ry.max(10.0)).max(s.top.y + 24.0)),
            )
        };
        let r = r.intersect(safe);
        if r.width() < 2.0 || r.height() < 2.0 {
            continue;
        }
        acc = Some(match acc {
            Some(a) => a.union(r),
            None => r,
        });
    }
    let mut rect = acc?;
    // 太小的层给一个最小包围盒，免得三个手柄叠在一起点不中
    if rect.width() < 72.0 || rect.height() < 64.0 {
        rect = egui::Rect::from_center_size(
            rect.center(),
            egui::vec2(rect.width().max(72.0), rect.height().max(64.0)),
        )
        .intersect(safe);
    }
    // 锚点用主目标的真实地面点，缩放 / 旋转围绕特效根部而不是屏幕包围盒中心
    let anchor = targets
        .first()
        .and_then(|&i| clips.get(i))
        .map(|c| crate::vfx_render::vfx_effect_anchor(full, cam, &c.params))
        .unwrap_or_else(|| egui::pos2(rect.center().x, rect.bottom()));
    let anchor = egui::pos2(
        anchor.x.clamp(full.left() + 10.0, full.right() - 10.0),
        anchor.y.clamp(full.top() + 10.0, full.bottom() - 10.0),
    );
    let scale_pos = egui::pos2(rect.right(), rect.bottom());
    let rot_pos = egui::pos2(
        rect.center().x.clamp(full.left() + 14.0, full.right() - 14.0),
        (rect.top() - 26.0).max(full.top() + 14.0),
    );
    Some(StageGizmo {
        rect,
        anchor,
        scale_pos,
        rot_pos,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayerDockBtnKind {
    Split,
    Hide,
    ShowAll,
    Exit,
}

struct LayerDockChip {
    clip: usize,
    rect: Rect,
    name: String,
    color: [u8; 3],
}

struct LayerDockBtn {
    kind: LayerDockBtnKind,
    rect: Rect,
    label: String,
    primary: bool,
}

struct LayerDockPlan {
    rect: Rect,
    chips: Vec<LayerDockChip>,
    buttons: Vec<LayerDockBtn>,
    hint: Option<(Rect, String, bool)>,
}

/// 把一排层名按最大宽度折成一行或两行（纯几何，方便单测）。
fn wrap_layer_chip_rects(
    widths: &[f32],
    x0: f32,
    y0: f32,
    max_w: f32,
    h: f32,
    gap_x: f32,
    gap_y: f32,
) -> (Vec<Rect>, f32, f32) {
    let mut rects = Vec::with_capacity(widths.len());
    let (mut x, mut y) = (x0, y0);
    let mut row_w = 0.0f32;
    let mut max_row = 0.0f32;
    let mut rows = 1usize;
    for (k, &w) in widths.iter().enumerate() {
        if k > 0 && row_w + gap_x + w > max_w + 0.01 {
            max_row = max_row.max(row_w);
            x = x0;
            y += h + gap_y;
            row_w = 0.0;
            rows += 1;
        }
        if row_w > 0.0 {
            x += gap_x;
            row_w += gap_x;
        }
        rects.push(Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)));
        x += w;
        row_w += w;
    }
    max_row = max_row.max(row_w);
    let total_h = rows as f32 * h + rows.saturating_sub(1) as f32 * gap_y;
    (rects, max_row, total_h)
}

fn layer_dock_plan(
    ui: &Ui,
    full: Rect,
    vfx: &VfxState,
    active: &[usize],
) -> Option<LayerDockPlan> {
    let active: Vec<usize> = active
        .iter()
        .copied()
        .filter(|i| *i < vfx.clips.len())
        .collect();
    if active.is_empty() {
        return None;
    }
    let pp = ui.painter();
    let measure = |s: &str, size: f32| -> f32 {
        pp.layout_no_wrap(s.to_string(), FontId::proportional(size), Color32::WHITE)
            .size()
            .x
    };
    let chip_h = 24.0f32;
    let chip_gap_x = 4.0f32;
    let chip_gap_y = 4.0f32;
    let pad_x = 9.0f32;
    let pad_y = 7.0f32;
    let btn_h = 22.0f32;
    let btn_gap = 4.0f32;
    let max_inner = (full.width() - 32.0).clamp(220.0, 860.0);

    let mut names: Vec<(usize, String, f32, [u8; 3])> = Vec::new();
    for (row, &i) in active.iter().enumerate() {
        let c = &vfx.clips[i];
        let name = c.layer_name(vfx.name_en).to_string();
        let w = (measure(&name, 11.5) + 24.0).max(46.0);
        names.push((i, name, w, LAYER_DOTS[row % LAYER_DOTS.len()]));
    }
    let widths: Vec<f32> = names.iter().map(|n| n.2).collect();

    let sel_i = vfx.selected_clip.filter(|i| active.contains(i));
    let sel_info = sel_i.and_then(|i| {
        vfx.clips.get(i).map(|c| {
            (
                i,
                c.kind,
                c.layer,
                c.layer_name(vfx.name_en).to_string(),
                vfx.layer_hidden(c.kind, c.layer),
            )
        })
    });
    let has_filter = vfx.isolate_layer.is_some() || !vfx.hidden_layers.is_empty();

    let hint_text = match &sel_info {
        Some((_, _, _, name, hidden)) => {
            format!("当前「{}」{}", name, if *hidden { "（已隐藏）" } else { "" })
        }
        None => {
            if full.width() < 660.0 {
                "悬停高亮 · 左键孤立 · 右键隐藏".to_string()
            } else {
                "悬停高亮 · 左键孤立 · 右键隐藏（按住滑过多层）".to_string()
            }
        }
    };
    let hint_size = if sel_info.is_some() { 11.5 } else { 11.0 };
    let hint_w = measure(&hint_text, hint_size);

    let mut left_btns: Vec<(LayerDockBtnKind, String, f32, bool)> = Vec::new();
    if let Some((_, _, _, _, hidden)) = &sel_info {
        let split_w = measure("切开 (S)", 11.5) + 16.0;
        left_btns.push((LayerDockBtnKind::Split, "切开 (S)".to_string(), split_w, true));
        let hide_label = if *hidden { "显示" } else { "隐藏" };
        let hide_w = measure(hide_label, 11.5) + 16.0;
        left_btns.push((LayerDockBtnKind::Hide, hide_label.to_string(), hide_w, false));
    }
    let mut right_btns: Vec<(LayerDockBtnKind, String, f32, bool)> = Vec::new();
    if has_filter {
        let sw = measure("显示全部", 11.5) + 16.0;
        right_btns.push((LayerDockBtnKind::ShowAll, "显示全部".to_string(), sw, false));
    }
    let ew = measure("退出", 11.5) + 16.0;
    right_btns.push((LayerDockBtnKind::Exit, "退出".to_string(), ew, false));

    let left_bw: f32 = if left_btns.is_empty() {
        0.0
    } else {
        8.0 + left_btns.iter().map(|b| b.2).sum::<f32>()
            + btn_gap * left_btns.len().saturating_sub(1) as f32
    };
    let right_bw: f32 = right_btns.iter().map(|b| b.2).sum::<f32>()
        + btn_gap * right_btns.len().saturating_sub(1) as f32;
    let row2_w = hint_w + left_bw + 14.0 + right_bw;

    let (_, max_row_w, total_chip_h) = wrap_layer_chip_rects(
        &widths,
        0.0,
        0.0,
        max_inner,
        chip_h,
        chip_gap_x,
        chip_gap_y,
    );
    let dock_w = (max_row_w.max(row2_w) + pad_x * 2.0).min(full.width() - 12.0);
    let row_gap = 6.0f32;
    let dock_h = pad_y * 2.0 + total_chip_h + row_gap + btn_h;
    let min_x = full.left() + 6.0;
    let max_x = (full.right() - dock_w - 6.0).max(min_x);
    let dock_x = (full.center().x - dock_w * 0.5).clamp(min_x, max_x);
    let dock_y = (full.bottom() - 22.0 - dock_h).max(full.top() + 72.0);
    let rect = Rect::from_min_size(egui::pos2(dock_x, dock_y), egui::vec2(dock_w, dock_h));
    let inner_w = (dock_w - pad_x * 2.0).max(10.0);
    let (chip_rects, _, _) = wrap_layer_chip_rects(
        &widths,
        dock_x + pad_x,
        dock_y + pad_y,
        inner_w,
        chip_h,
        chip_gap_x,
        chip_gap_y,
    );
    let chips: Vec<LayerDockChip> = names
        .into_iter()
        .zip(chip_rects)
        .map(|((clip, name, _, color), rect)| LayerDockChip {
            clip,
            rect,
            name,
            color,
        })
        .collect();

    let row2_center_y = dock_y + pad_y + total_chip_h + row_gap + btn_h * 0.5;
    let hint_rect = Rect::from_min_size(
        egui::pos2(dock_x + pad_x, row2_center_y - 9.0),
        egui::vec2(hint_w, 18.0),
    );
    let mut buttons: Vec<LayerDockBtn> = Vec::new();
    let mut cx = dock_x + pad_x + hint_w;
    if !left_btns.is_empty() {
        cx += 8.0;
        for (kind, label, w, primary) in left_btns {
            buttons.push(LayerDockBtn {
                kind,
                rect: Rect::from_min_size(
                    egui::pos2(cx, row2_center_y - btn_h * 0.5),
                    egui::vec2(w, btn_h),
                ),
                label,
                primary,
            });
            cx += w + btn_gap;
        }
    }
    let mut rx = dock_x + dock_w - pad_x - right_bw;
    for (kind, label, w, primary) in right_btns {
        buttons.push(LayerDockBtn {
            kind,
            rect: Rect::from_min_size(
                egui::pos2(rx, row2_center_y - btn_h * 0.5),
                egui::vec2(w, btn_h),
            ),
            label,
            primary,
        });
        rx += w + btn_gap;
    }
    Some(LayerDockPlan {
        rect,
        chips,
        buttons,
        hint: Some((hint_rect, hint_text, sel_info.is_some())),
    })
}

fn layer_hl_color(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 84, 102, alpha)
}

/// 画一层的本体轮廓高亮：强度 0=全部层的淡轮廓，1=选中 / 孤立，2=悬停红色高亮，3=隐藏层极淡位置提示。
fn paint_layer_silhouette(
    pp: &egui::Painter,
    s: &crate::vfx_render::LayerShape,
    name: &str,
    strength: u8,
) {
    let (fill_a, stroke_a, sw) = match strength {
        0 => (8u8, 48u8, 1.0f32),
        1 => (20, 150, 1.4),
        2 => (58, 242, 2.0),
        _ => (3, 24, 1.0),
    };
    let is_ring = s.flat && (name.contains('环') || name.to_ascii_lowercase().contains("ring"));
    if s.flat {
        let radius = egui::vec2(s.rx.max(8.0), s.ry.max(4.0));
        if strength == 2 {
            pp.add(egui::Shape::ellipse_stroke(
                s.cpt,
                radius + egui::vec2(3.0, 2.0),
                Stroke::new(5.0f32, layer_hl_color(36)),
            ));
        }
        if is_ring {
            let ring_w = (s.ry * 0.42).clamp(10.0, 28.0);
            let ring_a = match strength {
                0 => 14,
                1 => 30,
                2 => 68,
                _ => 8,
            };
            pp.add(egui::Shape::ellipse_stroke(
                s.cpt,
                radius,
                Stroke::new(ring_w, layer_hl_color(ring_a)),
            ));
            pp.add(egui::Shape::ellipse_stroke(
                s.cpt,
                radius,
                Stroke::new(sw, layer_hl_color(stroke_a)),
            ));
            if strength == 1 || strength == 2 {
                let inner = egui::vec2(
                    (s.rx - ring_w * 0.32).max(2.0),
                    (s.ry - ring_w * 0.30).max(1.0),
                );
                pp.add(egui::Shape::ellipse_stroke(
                    s.cpt,
                    inner,
                    Stroke::new(1.0f32, layer_hl_color(stroke_a / 2)),
                ));
            }
        } else {
            pp.add(egui::Shape::ellipse_filled(
                s.cpt,
                radius,
                layer_hl_color(fill_a),
            ));
            pp.add(egui::Shape::ellipse_stroke(
                s.cpt,
                radius,
                Stroke::new(sw, layer_hl_color(stroke_a)),
            ));
        }
        return;
    }
    if s.external {
        // 外部贴图 / 序列帧：直接按该层外接范围画圆角高亮
        let r = s.rect.expand(1.0);
        if strength == 2 {
            pp.rect_stroke(
                r.expand(2.5),
                CornerRadius::same(12),
                Stroke::new(5.0f32, layer_hl_color(34)),
                StrokeKind::Middle,
            );
        }
        pp.rect_filled(r, CornerRadius::same(12), layer_hl_color(fill_a));
        pp.rect_stroke(
            r,
            CornerRadius::same(12),
            Stroke::new(sw, layer_hl_color(stroke_a)),
            StrokeKind::Inside,
        );
        return;
    }
    // 竖向层：底部椭圆 + 向上略收窄的柱体轮廓
    let base = s.cpt;
    let top = s.top;
    let rx_b = s.rx.max(8.0);
    let ry_b = s.ry.max(4.0);
    let rx_t = (rx_b * 0.58).max(4.0);
    let ry_t = (ry_b * 0.58).max(2.0);
    let mut pts = Vec::with_capacity(24);
    const SEG: usize = 10;
    for k in 0..=SEG {
        let a = std::f32::consts::PI * k as f32 / SEG as f32;
        pts.push(egui::pos2(base.x + rx_b * a.cos(), base.y + ry_b * a.sin()));
    }
    for k in 0..=SEG {
        let a = std::f32::consts::PI + std::f32::consts::PI * k as f32 / SEG as f32;
        pts.push(egui::pos2(top.x + rx_t * a.cos(), top.y + ry_t * a.sin()));
    }
    if strength == 2 {
        pp.add(egui::Shape::convex_polygon(
            pts.clone(),
            Color32::TRANSPARENT,
            Stroke::new(6.0f32, layer_hl_color(34)),
        ));
    }
    pp.add(egui::Shape::convex_polygon(
        pts,
        layer_hl_color(fill_a),
        Stroke::new(sw, layer_hl_color(stroke_a)),
    ));
}

fn paint_layer_dock(
    pp: &egui::Painter,
    theme: &Theme,
    plan: &LayerDockPlan,
    vfx: &VfxState,
    hover_chip: Option<usize>,
    hover_btn: Option<LayerDockBtnKind>,
) {
    let r = plan.rect;
    let dark = Color32::from_rgb(24, 15, 8);
    pp.rect_filled(
        r,
        CornerRadius::same(11),
        Color32::from_rgba_unmultiplied(16, 13, 10, 240),
    );
    pp.rect_stroke(
        r,
        CornerRadius::same(11),
        Stroke::new(1.0f32, Colors::alpha(theme.colors.accent, 70)),
        StrokeKind::Inside,
    );
    pp.line_segment(
        [
            egui::pos2(r.left() + 12.0, r.top() + 0.6),
            egui::pos2(r.right() - 12.0, r.top() + 0.6),
        ],
        Stroke::new(1.0f32, Color32::from_rgba_unmultiplied(255, 255, 255, 20)),
    );
    for ch in &plan.chips {
        let clip = vfx.clips.get(ch.clip);
        let hidden = clip.map_or(false, |c| vfx.layer_hidden(c.kind, c.layer));
        let isolated = clip.map_or(false, |c| vfx.isolate_layer == Some((c.kind, c.layer)));
        let selected =
            vfx.selected_clip == Some(ch.clip) || vfx.selected_clips.contains(&ch.clip);
        let hovered = hover_chip == Some(ch.clip);
        let base = Color32::from_rgb(ch.color[0], ch.color[1], ch.color[2]);
        let (fill, stroke, fg, dot_fill, dot_stroke, struck) = if hovered {
            (
                Color32::from_rgb(236, 70, 86),
                Color32::from_rgb(255, 165, 174),
                Color32::WHITE,
                Color32::WHITE,
                Color32::WHITE,
                false,
            )
        } else if isolated || selected {
            (
                Colors::alpha(theme.colors.accent, 240),
                Colors::alpha(theme.colors.accent, 255),
                dark,
                dark,
                dark,
                false,
            )
        } else if hidden {
            (
                Color32::from_rgba_unmultiplied(31, 28, 25, 238),
                Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                theme.colors.text_3,
                Color32::TRANSPARENT,
                Color32::from_rgba_unmultiplied(150, 140, 130, 220),
                true,
            )
        } else {
            (
                Color32::from_rgba_unmultiplied(37, 32, 27, 238),
                Colors::alpha(base, 120),
                Color32::from_rgb(246, 240, 232),
                base,
                base,
                false,
            )
        };
        pp.rect_filled(ch.rect, CornerRadius::same(7), fill);
        pp.rect_stroke(
            ch.rect,
            CornerRadius::same(7),
            Stroke::new(1.0f32, stroke),
            StrokeKind::Inside,
        );
        let dot = ch.rect.left_center() + egui::vec2(10.5, 0.0);
        pp.circle_filled(dot, 3.0, dot_fill);
        pp.circle_stroke(dot, 3.0, Stroke::new(1.0f32, dot_stroke));
        if struck {
            pp.line_segment(
                [dot + egui::vec2(-3.4, 3.4), dot + egui::vec2(3.4, -3.4)],
                Stroke::new(1.2f32, Color32::from_rgba_unmultiplied(170, 160, 150, 230)),
            );
        }
        pp.text(
            ch.rect.left_center() + egui::vec2(17.5, 0.0),
            Align2::LEFT_CENTER,
            &ch.name,
            FontId::proportional(11.5),
            fg,
        );
    }
    if let Some((hr, text, selected)) = &plan.hint {
        pp.text(
            hr.left_center(),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(if *selected { 11.5 } else { 11.0 }),
            if *selected {
                Colors::alpha(theme.colors.accent, 255)
            } else {
                theme.colors.text_2
            },
        );
    }
    for b in &plan.buttons {
        let hovered = hover_btn == Some(b.kind);
        let (fill, stroke, fg) = if b.primary {
            (
                Colors::alpha(theme.colors.accent, 245),
                Colors::alpha(theme.colors.accent, 255),
                dark,
            )
        } else if hovered {
            (
                Colors::alpha(theme.colors.accent, 84),
                Colors::alpha(theme.colors.accent, 230),
                Color32::from_rgb(255, 245, 232),
            )
        } else {
            (
                Color32::from_rgba_unmultiplied(43, 37, 31, 238),
                Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                Color32::from_rgb(236, 230, 222),
            )
        };
        pp.rect_filled(b.rect, CornerRadius::same(6), fill);
        pp.rect_stroke(
            b.rect,
            CornerRadius::same(6),
            Stroke::new(1.0f32, stroke),
            StrokeKind::Inside,
        );
        pp.text(
            b.rect.center(),
            Align2::CENTER_CENTER,
            &b.label,
            FontId::proportional(11.5),
            fg,
        );
    }
}

impl VfxState {
    /// 第 68 轮：导入自定义舞台模型弹窗（.glb / .obj）。成功后切到「自定义」舞台并落盘路径。
    fn show_model_dialog(&mut self, ctx: &egui::Context, theme: &Theme) -> Option<String> {
        if !self.model_dialog_open {
            return None;
        }
        let mut msg: Option<String> = None;
        let mut open = true;
        let mut submit = false;
        let mut cancel = false;
        let mut clear = false;
        let current = crate::stage_actor::custom_model_info();
        egui::Window::new("导入自定义舞台模型")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(RichText::new("用 .glb 或 .obj 模型替换预览舞台里的建模")
                    .size(13.0).strong().color(egui::Color32::from_rgb(26, 26, 30)));
                ui.add_space(4.0);
                ui.label(RichText::new("自动水平居中、脚底贴地、等比缩放到 1.85 m；内嵌贴图/材质暂用暖灰基色 + 舞台实时打光。")
                    .size(11.5).color(egui::Color32::from_rgb(70, 70, 78)));
                ui.add_space(8.0);
                ui.label(RichText::new("模型文件路径（.glb / .obj）").size(11.5).color(egui::Color32::from_rgb(70, 70, 78)));
                let resp = ui.add(
                    TextEdit::singleline(&mut self.model_dialog_input)
                        .font(FontId::new(12.0, egui::FontFamily::Monospace))
                        .hint_text(RichText::new("例如 D:/models/hero.glb").size(12.0).color(egui::Color32::from_rgb(110, 110, 118)))
                        .desired_width(f32::INFINITY),
                );
                if resp.changed() {
                    self.model_dialog_error = None;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                ui.add_space(6.0);
                if let Some((name, path)) = &current {
                    ui.label(RichText::new(format!("当前自定义模型：{name} · {path}"))
                        .size(11.0).color(egui::Color32::from_rgb(110, 110, 118)));
                }
                if let Some(err) = &self.model_dialog_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err.clone()).size(11.5).color(egui::Color32::from_rgb(176, 36, 36)));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if w::chip(ui, theme, "加载并预览", true).clicked() {
                        submit = true;
                    }
                    if w::chip(ui, theme, "取消", false).clicked() {
                        cancel = true;
                    }
                    if current.is_some() && w::chip(ui, theme, "移除自定义模型", false).clicked() {
                        clear = true;
                    }
                });
            });
        if clear {
            crate::stage_actor::clear_custom_model();
            self.stage_model_path.clear();
            if self.stage == 4 {
                self.stage = 0;
            }
            msg = Some("已移除自定义舞台模型".into());
            self.model_dialog_open = false;
        }
        if submit {
            match persist::resolve_model_path(&self.model_dialog_input) {
                Ok(p) => match crate::stage_actor::load_custom_model(&p) {
                    Ok((name, nv, nt)) => {
                        self.stage_model_path = p.display().to_string();
                        self.stage = 4;
                        self.model_dialog_open = false;
                        self.model_dialog_error = None;
                        msg = Some(format!("已换模型：{name}（{nv} 顶点 / {nt} 三角形）· 舞台已切到自定义"));
                    }
                    Err(e) => self.model_dialog_error = Some(e),
                },
                Err(e) => self.model_dialog_error = Some(e),
            }
        }
        if cancel || !open {
            self.model_dialog_open = false;
        }
        msg
    }

    /// 第 78 轮 · 换贴图弹窗：替换当前组件原材质，可还原原贴图；成功后随工程落盘。
    /// 第 79 轮：支持 PNG / JPG / WebP / GIF / BMP / TGA，GIF 自动播放，序列帧在右栏设置列 × 行 / 帧率。
    fn show_tex_dialog(&mut self, ctx: &egui::Context, theme: &Theme) -> Option<String> {
        if !self.tex_dialog_open {
            return None;
        }
        let mut msg: Option<String> = None;
        let mut open = true;
        let mut submit = false;
        let mut cancel = false;
        let mut clear = false;
        let current = self.current_tex_override();
        egui::Window::new("换贴图（PNG / JPG / WebP / GIF / 序列帧）")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(490.0)
            .show(ctx, |ui| {
                ui.set_max_width(490.0);
                ui.label(RichText::new("用一张图片贴图替换当前组件的原材质")
                    .size(13.0).strong().color(egui::Color32::from_rgb(26, 26, 30)));
                ui.add_space(4.0);
                ui.label(RichText::new("支持 PNG / JPG / WebP / GIF / BMP / TGA。透明底 PNG 最合适；GIF 动图按帧延时自动循环播放；序列帧图集换完后在右栏填「列 × 行 / 帧率」即可逐帧播放。整张自动适配并保持宽高比；仍可使用内容拆分裁切、混合模式、缩放 / 旋转和导出。颜色滑块与高光不改写原色。")
                    .size(11.5).color(egui::Color32::from_rgb(70, 70, 78)));
                ui.add_space(8.0);
                ui.label(RichText::new("图片文件路径（.png / .jpg / .webp / .gif / .bmp / .tga）").size(11.5).color(egui::Color32::from_rgb(70, 70, 78)));
                let resp = ui.add(
                    TextEdit::singleline(&mut self.tex_dialog_input)
                        .font(FontId::new(12.0, egui::FontFamily::Monospace))
                        .hint_text(RichText::new("例如 D:/textures/fire_custom.png 或 D:/textures/explosion.gif").size(12.0).color(egui::Color32::from_rgb(110, 110, 118)))
                        .desired_width(f32::INFINITY),
                );
                if resp.changed() {
                    self.tex_dialog_error = None;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                ui.add_space(6.0);
                if let Some(p) = &current {
                    let name = std::path::Path::new(p)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(p.as_str());
                    ui.label(RichText::new(format!("当前自定义贴图：{name} · {p}"))
                        .size(11.0).color(egui::Color32::from_rgb(110, 110, 118)));
                }
                if let Some(err) = &self.tex_dialog_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err.clone()).size(11.5).color(egui::Color32::from_rgb(176, 36, 36)));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if w::chip(ui, theme, "替换贴图", true).clicked() {
                        submit = true;
                    }
                    if w::chip(ui, theme, "取消", false).clicked() {
                        cancel = true;
                    }
                    if current.is_some() && w::chip(ui, theme, "还原原贴图", false).clicked() {
                        clear = true;
                    }
                });
            });
        if clear {
            match self.restore_tex_override() {
                Ok(m) => {
                    msg = Some(m);
                    self.tex_dialog_open = false;
                    self.tex_dialog_error = None;
                }
                Err(e) => self.tex_dialog_error = Some(e),
            }
        }
        if submit {
            let input = self.tex_dialog_input.clone();
            match self.apply_tex_override_to_target(&input) {
                Ok(m) => {
                    msg = Some(m);
                    self.tex_dialog_open = false;
                    self.tex_dialog_error = None;
                }
                Err(e) => self.tex_dialog_error = Some(e),
            }
        }
        if cancel || !open {
            self.tex_dialog_open = false;
        }
        msg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s82_vfx_lazy_load_hint_and_ensure() {
        // 懒加载：只带 8 套原生，不触发全量库
        let mut lazy = VfxState::new_lazy();
        assert!(!lazy.lib_loaded);
        assert_eq!(lazy.effects.len(), KIND_KEYS.len());
        let full = VfxState::new();
        assert!(full.lib_loaded);
        let total = full.effects.len();
        assert!(total > KIND_KEYS.len());
        // 不加载也能报出正确的总数（给设置页 / 状态栏）
        assert_eq!(lazy.total_effect_count_hint(), total);
        // 选中外部下标 → 自动补全，选中生效
        lazy.select(KIND_KEYS.len());
        assert!(lazy.lib_loaded);
        assert_eq!(lazy.effects.len(), total);
        assert_eq!(lazy.selected, KIND_KEYS.len());
        // 幂等：再 ensure 不会重复追加
        lazy.ensure_lib_loaded();
        assert_eq!(lazy.effects.len(), total);
        assert_eq!(lazy.total_effect_count_hint(), total);
    }

    #[test]
    fn s82_vfx_lazy_select_by_key_loads_library() {
        let mut lazy = VfxState::new_lazy();
        assert!(lazy.select_by_key("shader.energy_shield"));
        assert!(lazy.lib_loaded);
        assert!(lazy.effects[lazy.selected].key == "shader.energy_shield");
    }

    #[test]
    fn user_presets_roundtrip_through_file_and_apply() {
        let dir = std::env::temp_dir().join(format!("trit-vfx-preset-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("vfx_presets.toml");
        let mut st = VfxState::new();
        st.shape = 3;
        st.radius = 0.62;
        st.rate = 75.0;
        st.lifetime = 1.25;
        st.speed_p = 1.1;
        st.size = 0.14;
        st.count = 88.0;
        st.brightness = 1.3;
        st.noise = 0.22;
        st.turbulence = 0.44;
        st.gravity = 0.15;
        st.trail = 0.5;
        let p = VfxPreset::from_state("魔法圆环", &st);
        save_user_presets_to(&path, &[p.clone()]).unwrap();
        let loaded = load_user_presets_from(&path);
        assert_eq!(loaded, vec![p.clone()]);

        let mut st2 = VfxState::new();
        st2.apply_preset(&loaded[0]);
        assert_eq!(st2.shape, 3);
        assert!((st2.radius - 0.62).abs() < 1e-6);
        assert!((st2.lifetime - 1.25).abs() < 1e-6);
        assert!((st2.gravity - 0.15).abs() < 1e-6);
        assert!((st2.trail - 0.5).abs() < 1e-6);

        // 越界预设会被夹回体检范围
        let wild = VfxPreset {
            name: "wild".into(),
            lifetime: 99.0,
            brightness: 9.0,
            radius: -3.0,
            size: 0.0,
            rate: 0.0,
            ..p
        };
        st2.apply_preset(&wild);
        assert_eq!(st2.lifetime, 3.0);
        assert_eq!(st2.brightness, 2.0);
        assert!(st2.radius > 0.0 && st2.size > 0.0 && st2.rate > 0.0);

        // 损坏文件 / 不存在文件 → 空列表，不崩
        assert!(load_user_presets_from(&dir.join("missing.toml")).is_empty());
        fs::write(&path, "not toml [").unwrap();
        assert!(load_user_presets_from(&path).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builtin_presets_stay_within_health_ranges() {
        let bs = builtin_presets();
        assert_eq!(bs.len(), 3);
        for p in &bs {
            assert!(p.shape < 4);
            assert!(p.radius > 0.0 && p.size > 0.0 && p.rate > 0.0);
            assert!((0.05..=3.0).contains(&p.lifetime), "{}", p.name);
            assert!((0.05..=2.0).contains(&p.brightness), "{}", p.name);
            assert!(p.rate * p.count <= 12000.0, "{} 超发射预算", p.name);
        }
        // 三个预设的形状 / 运动特征应各不相同
        assert_ne!(bs[0].shape, bs[2].shape);
        assert_ne!(bs[1].shape, bs[2].shape);
    }

    #[test]
    fn thumb_params_follow_selected_state_and_vary_by_category() {
        let mut st = VfxState::new();
        st.selected = 0;
        st.shape = 2;
        st.radius = 0.9;
        st.turbulence = 0.77;
        let p0 = st.thumb_params(0);
        assert_eq!(p0.shape, 2);
        assert!((p0.radius - 0.9).abs() < 1e-6);
        assert!((p0.turbulence - 0.77).abs() < 1e-6);
        assert_eq!(p0.color, st.effects[0].color);
        // 未选中的卡片按各自类别参数 + 自己的颜色
        let i = st.effects.iter().position(|e| e.name == "烟雾").unwrap();
        let pi = st.thumb_params(i);
        assert_eq!(pi.color, st.effects[i].color);
        assert_ne!(pi.color, p0.color);
        assert!((pi.radius - 0.9).abs() > 0.1, "未选中卡片用类别默认参数");
        // 选中烟雾后，它的缩略图跟随滑块
        st.selected = i;
        let pi2 = st.thumb_params(i);
        assert_eq!(pi2.shape, 2);
        assert!((pi2.radius - 0.9).abs() < 1e-6);
    }

    #[test]
    fn template_clips_stay_whole_and_explode_only_when_asked() {
        let mut st = VfxState::new();
        assert_eq!(st.clips.len(), 1, "打开整套特效只保留 1 个片段，不自动拆层");
        let c = &st.clips[0];
        assert_eq!(c.kind, 0);
        assert!(c.is_whole());
        assert_eq!(c.layer, WHOLE_LAYER);
        assert_eq!(c.params.layers, paint::all_layers(0), "整套片段启用全部层");
        assert_eq!(c.start, 0.0);
        assert!((c.dur - st.effects[0].dur).abs() < 1e-6);
        assert_eq!(st.render_clips()[0].params.layers, paint::all_layers(0));
        // 切到另一套特效：仍然只是 1 个整套片段
        st.select(5);
        assert_eq!(st.clips.len(), 1);
        assert!(st.clips[0].is_whole() && st.clips[0].kind == 5);
        assert_eq!(st.clips[0].params.layers, paint::all_layers(5));
        assert!(st.selected_clip.is_none());
        // 存档往返：整套片段落盘为 layer="*"，读回仍是整套
        st.selected_clip = Some(0);
        let docs = st.clip_docs();
        assert_eq!(docs[0].layer, WHOLE_LAYER_KEY);
        let mut rt = VfxState::new();
        rt.clips_from_docs(&docs);
        assert_eq!(rt.clips.len(), 1);
        assert!(rt.clips[0].is_whole());
        assert_eq!(rt.clips[0].params.layers, paint::all_layers(5));
        // 只有用户明确拆分，才拆成 N 个独立图层片段
        let n = paint::layers_of(5).len();
        let msg = st.explode_selected_whole().unwrap();
        assert!(msg.contains(&format!("{n}")) && msg.contains("独立图层"), "{msg}");
        assert_eq!(st.clips.len(), n);
        assert!(st
            .clips
            .iter()
            .enumerate()
            .all(|(i, c)| c.kind == 5 && c.layer == i && c.params.layers == 1u32 << i));
        assert!(st.selected_clip.is_none());
    }

    #[test]
    fn s72_whole_clip_keeps_all_layers_and_explodes_only_on_request() {
        let mut st = VfxState::new();
        let n = paint::layers_of(0).len();
        let m0 = paint::all_layers(0);
        assert_eq!(st.clips.len(), 1);
        assert!(st.clips[0].is_whole());
        assert_eq!(st.clips[0].track(), 0);
        assert_eq!(st.clips[0].layer_name(false), "整套特效");
        assert_eq!(st.render_clips()[0].params.layers, m0);
        // 隐藏单层：片段仍是 1 个整套片段，渲染掩码只少这一位
        st.set_layer_hidden(0, 1, true);
        let rc = st.render_clips();
        assert_eq!(rc.len(), 1);
        assert_eq!(rc[0].params.layers, m0 & !(1u32 << 1));
        assert!(!rc[0].hidden);
        st.clear_layer_view_filter();
        // 孤立某层：整套片段只渲染该层
        st.isolate_layer_only(0, 2);
        let rc = st.render_clips();
        assert_eq!(rc[0].params.layers, 1u32 << 2);
        assert!(!rc[0].hidden);
        st.clear_layer_view_filter();
        // 整段隐藏：hidden = true、掩码 0
        st.set_layer_hidden(0, WHOLE_LAYER, true);
        let rc = st.render_clips();
        assert_eq!(rc[0].params.layers, 0);
        assert!(rc[0].hidden);
        st.clear_layer_view_filter();
        // 视口右键整套片段：不再出现「只保留此组件」，只给显式拆分入口
        let vm = st.viewport_menu_items(Some(0));
        assert!(!vm.iter().any(|it| it.label.contains("只保留此组件")));
        assert!(vm
            .iter()
            .any(|it| it.label.contains(&format!("拆分为 {n} 个独立图层"))));
        let cm = st.clip_menu_items(0);
        assert!(cm.iter().any(|it| {
            it.label.contains("拆分为") && matches!(it.exec, crate::cmd::Exec::VfxWholeExplode)
        }));
        // 仅选中整套片段不会拆层
        st.select_only(0);
        assert_eq!(st.clips.len(), 1);
        assert!(st.clips[0].is_whole());
        // 明确点组件库某一层：先拆成 N 个独立片段再选中该层
        let msg = st.select_layer(0, 1).unwrap();
        assert!(msg.contains(&format!("已拆分为 {n} 个独立图层")), "{msg}");
        assert_eq!(st.clips.len(), n);
        assert!(st
            .clips
            .iter()
            .enumerate()
            .all(|(i, c)| c.layer == i && c.params.layers == 1u32 << i));
        assert_eq!(st.selected_clip, Some(1));
        // 已是独立图层时再按「拆分」会提示而不是乱拆
        st.select_only(1);
        assert!(st.explode_selected_whole().is_err());
    }

    #[test]
    fn add_component_places_single_layer_at_playhead_and_selects_it() {
        let mut st = VfxState::new();
        st.time = 0.63;
        let i = st.add_component(5, 2, st.time); // 魔法阵 · 符文圈（法阵轨）
        let c = &st.clips[i];
        assert_eq!(st.selected_clip, Some(i));
        assert_eq!(c.kind, 5);
        assert_eq!(c.layer, 2);
        assert_eq!(c.track(), 2);
        assert_eq!(c.params.layers, 1u32 << 2);
        assert!((c.start - 0.64).abs() < 1e-5, "起点吸附到 0.02s 栅格");
        // 跨特效组合：时间线里同时有火焰与魔法阵的片段，且总时长覆盖更晚的片段
        assert!(st.clips.iter().any(|x| x.kind == 0));
        assert!(st.timeline_duration() >= c.end() - 1e-4);
        // 越界层不会加进去
        let before = st.clips.len();
        assert_eq!(st.add_component(5, 99, 0.0), usize::MAX);
        assert_eq!(st.clips.len(), before);
    }

    #[test]
    fn split_clip_keeps_continuity_and_delete_layer_clears_all_pieces() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.selected_clip = Some(3);
        st.time = 0.50;
        let orig = st.clips[3].clone();
        let msg = st.split_selected().unwrap();
        assert!(msg.contains("分割"), "{msg}");
        assert_eq!(st.clips.len(), paint::layers_of(0).len() + 1);
        let left = &st.clips[3];
        let right = &st.clips[st.clips.len() - 1];
        assert_eq!(st.selected_clip, Some(st.clips.len() - 1));
        assert!((left.start - orig.start).abs() < 1e-6);
        assert!((left.dur - 0.50).abs() < 1e-5);
        assert!((right.start - 0.50).abs() < 1e-5);
        assert!((right.dur - (orig.dur - 0.50)).abs() < 1e-4);
        assert!((right.offset - 0.50).abs() < 1e-5, "右半段带时间偏移，画面连续");
        assert_eq!(right.params.layers, left.params.layers);
        // 播放头在片段外时拒绝分割
        st.time = 5.0;
        assert!(st.split_selected().is_err());
        // 删除整层：两段一起删掉
        let removed = st.delete_layer(orig.kind, orig.layer);
        assert_eq!(removed, 2);
        assert!(st
            .clips
            .iter()
            .all(|c| !(c.kind == orig.kind && c.layer == orig.layer)));
        assert!(st.selected_clip.is_none());
    }

    #[test]
    fn sliders_write_back_to_selected_clip_or_whole_effect() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        let n = st.clips.len();
        // 没选中片段：滑块改动写到当前特效的全部片段
        st.brightness = 1.9;
        st.write_sliders_to_clips();
        assert!(st.clips.iter().all(|c| (c.params.brightness - 1.9).abs() < 1e-6));
        assert!(
            st.clips.iter().all(|c| c.params.layers.count_ones() == 1),
            "层掩码不被覆盖"
        );
        // 选中一个片段：只改它
        st.selected_clip = Some(2);
        st.brightness = 0.7;
        st.write_sliders_to_clips();
        assert!((st.clips[2].params.brightness - 0.7).abs() < 1e-6);
        assert!((st.clips[0].params.brightness - 1.9).abs() < 1e-6);
        // 复制 / 删除 / 清空
        let dup = st.duplicate_selected().unwrap();
        assert!(dup.contains("复制"), "{dup}");
        assert_eq!(st.clips.len(), n + 1);
        st.selected_clip = Some(st.clips.len() - 1);
        let del = st.delete_selected().unwrap();
        assert!(del.contains("删除"), "{del}");
        assert_eq!(st.clips.len(), n);
        assert_eq!(st.clear_timeline(), n);
        assert!(st.clips.is_empty());
        assert_eq!(st.timeline_duration(), st.duration().clamp(0.5, 60.0));
    }

    #[test]
    fn timeline_lanes_stack_overlapping_clips_and_render_clips_match() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        let area = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(900.0, 240.0));
        let g = tl_geom(area, st.timeline_duration(), &st.clips, 0.0, st.timeline_duration());
        let total_lanes: usize = g.track_lanes.iter().sum();
        assert_eq!(total_lanes, st.clips.len(), "全部从 0 秒开始 → 每段各占一条泳道");
        for (_, r) in &g.clip_rects {
            assert!(r.width() >= 4.0 && r.height() >= 8.0);
        }
        let rc = st.render_clips();
        assert_eq!(rc.len(), st.clips.len());
        assert_eq!(rc[0].params.layers, 1);
        assert_eq!(rc[0].offset, 0.0);
    }

    #[test]
    fn tracks_are_three_without_smoke_and_every_layer_fits() {
        assert_eq!(paint::TRACK_NAMES, ["光效", "粒子", "法阵"]);
        for kind in 0..8 {
            for d in paint::layers_of(kind) {
                assert!(
                    (d.track as usize) < paint::TRACK_NAMES.len(),
                    "{kind} · {} 落在不存在的轨道 {}",
                    d.name,
                    d.track
                );
            }
        }
        // 原烟尘层（烟柱 / 烟雾主体 / 低雾 / 背后暗烟 …）并入粒子轨
        let fire_smoke = paint::layer_def(0, 0).unwrap();
        assert_eq!(fire_smoke.name, "烟柱");
        assert_eq!(fire_smoke.track, 1);
        assert_eq!(paint::layer_def(3, 1).unwrap().name, "烟雾主体");
        assert_eq!(paint::layer_def(3, 1).unwrap().track, 1);
        assert_eq!(paint::layer_def(7, 3).unwrap().name, "背后暗烟");
        assert_eq!(paint::layer_def(7, 3).unwrap().track, 1);

        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        for c in &st.clips {
            assert!(c.track() < 3);
        }
        let area = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(900.0, 240.0));
        let g = tl_geom(area, st.timeline_duration(), &st.clips, 0.0, st.timeline_duration());
        assert_eq!(g.track_lanes.len(), 3);
        assert_eq!(g.track_lanes.iter().sum::<usize>(), st.clips.len());
    }

    #[test]
    fn default_categories_cover_every_component_and_effect_once_without_smoke() {
        let cats = default_categories();
        let names: Vec<&str> = cats.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "光效", "粒子", "法阵", "火焰", "雷电", "爆炸", "烟雾", "雨雪", "魔法阵", "引擎",
                "像素", "写实", "二次元", "风格化", "着色器", "Godot", "Unity", "UE"
            ]
        );
        assert!(names.iter().all(|n| !n.contains("烟尘")), "默认分类里不该再有烟尘");
        // 轨道分类按规则自动归类，不把上千个编号写进分类文件
        for c in &cats[..3] {
            assert!(c.comps.is_empty() && c.effects.is_empty());
            assert!(matches!(auto_cat(&c.name), AutoCat::Track(_)));
        }
        // 原生 69 层组件编号唯一合法，每层恰好落在一个轨道分类里
        let mut seen: Vec<String> = Vec::new();
        let mut total = 0usize;
        for k in 0..8 {
            for l in 0..paint::layers_of(k).len() {
                let id = comp_id(k, l);
                assert!(is_valid_comp_id(&id), "非法组件编号 {id}");
                assert!(!seen.contains(&id), "组件编号重复 {id}");
                seen.push(id);
                total += 1;
            }
        }
        assert_eq!(total, 69);
        let assigned: usize = (0..3).map(|t| cats_track_count_raw(8, t)).sum();
        assert_eq!(assigned, total, "所有组件都分好类了");

        // 整套特效：原生 8 套每套恰好一个分类（暗影冲击随爆炸、治疗光环随魔法阵）
        let mut fx: Vec<&str> = Vec::new();
        for c in &cats[3..9] {
            assert!(c.comps.is_empty());
            for k in &c.effects {
                assert!(!fx.contains(&k.as_str()), "特效重复归类 {k}");
                fx.push(k);
            }
        }
        fx.sort();
        let mut all: Vec<&str> = KIND_KEYS.to_vec();
        all.sort();
        assert_eq!(fx, all);
        // 引擎 / 像素两类按来源自动归类，清单为空也不用手写
        assert_eq!(auto_cat(&cats[9].name), AutoCat::Engine);
        assert_eq!(auto_cat(&cats[10].name), AutoCat::Pixel);
        assert_eq!(auto_cat(&cats[11].name), AutoCat::Realistic);
        assert_eq!(auto_cat(&cats[12].name), AutoCat::Anime);
        assert_eq!(auto_cat(&cats[13].name), AutoCat::Stylized);
        assert_eq!(auto_cat(&cats[14].name), AutoCat::Shader);
        assert_eq!(auto_cat(&cats[15].name), AutoCat::Godot);
        assert_eq!(auto_cat(&cats[16].name), AutoCat::Unity);
        assert_eq!(auto_cat(&cats[17].name), AutoCat::Unreal);
        assert!(cats[9..18].iter().all(|c| c.effects.is_empty()));
        // Godot / Unity 超过 4 个字也要原样保留（自动分类名豁免截断）
        assert_eq!(clean_cat_name("Godot"), "Godot");
        assert_eq!(clean_cat_name("Unity"), "Unity");
        assert_eq!(clean_cat_name("UE"), "UE");

        let mut st = VfxState::new();
        assert_eq!(st.effects.len(), 8 + crate::vfx_lib::lib().effects.len());
        assert!(st.effects.len() >= 1000, "特效总数 {}", st.effects.len());
        let n_ext = st.effects.len() - 8;
        st.categories = cats;
        st.cat_filter = 0;
        // 页签可见性：组件库看到 3 条轨道 + 引擎 / 像素 / 三风格；总特效看到 6 个原生类 + 来源分类
        assert_eq!(st.visible_cats(0), vec![0, 1, 2, 9, 10, 11, 12, 13, 14, 15, 16, 17]);
        assert_eq!(st.visible_cats(1), vec![3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]);
        assert_eq!(st.cat_comp_count(0), cats_track_count(&st, 0));
        assert_eq!(st.cat_comp_count(1), cats_track_count(&st, 1));
        assert_eq!(st.cat_comp_count(2), cats_track_count(&st, 2));
        assert_eq!(st.cat_effect_count(5), 2); // 爆炸：爆炸 + 暗影冲击
        assert_eq!(st.cat_effect_count(8), 2); // 魔法阵：魔法阵 + 治疗光环
        assert_eq!(st.cat_effect_count(9), st.effects.iter().filter(|e| e.source == 1).count());
        assert_eq!(
            st.cat_effect_count(10),
            st.effects.iter().filter(|e| e.source == 2 || e.source == 3).count()
        );
        assert_eq!(st.cat_effect_count(0), 0, "轨道分类只收组件，不收整套特效");
        // 自动分类的组件数 == 各层之和；外部特效至少贡献 n_ext 个可单独添加的组件
        assert!(st.cat_comp_count(9) >= n_ext.min(275));
        let pix_n = st.effects.iter().filter(|e| e.source == 2 || e.source == 3).count();
        assert_eq!(st.cat_comp_count(10), pix_n, "「像素」只收序列帧 / 像素特效");
        // 三风格：写实 / 二次元 / 风格化 各按 source 自动归类，件数与库内一致且都 > 0
        for (ci, src) in [(11usize, 4u8), (12, 5), (13, 6)] {
            let want = st.effects.iter().filter(|e| e.source == src).count();
            assert!(want >= 25, "source {src} 只有 {want} 套");
            assert_eq!(st.cat_effect_count(ci), want);
            // §64：三风格里混入了多图层 Kenney 特效（每套 4–6 层，可拆分），组件数 ≥ 整套数
            let multi: usize = st
                .effects
                .iter()
                .enumerate()
                .filter(|(_, e)| e.source == src)
                .map(|(k, _)| paint::layers_of(k).len())
                .sum();
            assert_eq!(st.cat_comp_count(ci), multi);
            assert!(st.cat_comp_count(ci) >= want);
            let k = st.effects.iter().position(|e| e.source == src).unwrap();
            assert!(st.effect_in_cat(ci, k));
            assert!(st.comp_in_cat(ci, k, 0));
            assert!(!st.effect_in_cat(9, k) && !st.effect_in_cat(10, k));
        }
        // 抽一个外部特效，核对它确实落进「引擎」/「像素」分类且能生成组件编号
        if let Some(k) = st.effects.iter().position(|e| e.source == 1) {
            assert!(st.effect_in_cat(9, k));
            assert!(!st.effect_in_cat(10, k));
            assert!(st.comp_in_cat(9, k, 0));
            let id = comp_id(k, 0);
            assert!(is_valid_comp_id(&id), "外部组件编号应合法：{id}");
        }
        if let Some(k) = st.effects.iter().position(|e| e.source == 2 || e.source == 3) {
            assert!(st.effect_in_cat(10, k));
            assert!(!st.effect_in_cat(9, k));
            assert!(st.comp_in_cat(10, k, 0));
        }
        // 三个引擎来源分类：Godot(15) / Unity(16) / UE(17)，按 source 自动归类、件数与库一致且都 > 0
        for (ci, src, min_n) in [(15usize, 8u8, 30usize), (16, 9, 8), (17, 10, 5)] {
            let want = st.effects.iter().filter(|e| e.source == src).count();
            assert_eq!(want, min_n, "source {src} 转换数量 {want}");
            assert_eq!(st.cat_effect_count(ci), want);
            let multi: usize = st
                .effects
                .iter()
                .enumerate()
                .filter(|(_, e)| e.source == src)
                .map(|(k, _)| paint::layers_of(k).len())
                .sum();
            assert_eq!(st.cat_comp_count(ci), multi);
            let k = st.effects.iter().position(|e| e.source == src).unwrap();
            assert!(st.effect_in_cat(ci, k));
            assert!(st.comp_in_cat(ci, k, 0));
            for other in [15usize, 16, 17] {
                if other != ci {
                    assert!(!st.effect_in_cat(other, k));
                    assert!(!st.comp_in_cat(other, k, 0));
                }
            }
        }
        // 搜索来源词：godot / unity / unreal 都能命中各自引擎的特效
        for (word, src) in [("godot", 8u8), ("unity", 9), ("unreal", 10)] {
            let toks = search_tokens(word);
            let ks: Vec<usize> = st
                .effects
                .iter()
                .enumerate()
                .filter(|(_, e)| e.source == src)
                .map(|(k, _)| k)
                .collect();
            assert!(!ks.is_empty());
            assert!(ks.iter().all(|&k| effect_matches_tokens(&st.effects[k], &toks)), "{word}");
            let other = st.effects.iter().position(|e| e.source == src % 10 + 1).unwrap();
            assert!(!effect_matches_tokens(&st.effects[other], &toks) || word == "unity");
        }
    }

    #[test]
    fn s73_shader_category_defaults_and_migration() {
        let defs = crate::shader_fx::defs();
        assert_eq!(defs.len(), 25, "25 套独立 GLSL 着色器");
        // 每套都有独立的 GLSL effect 函数体；id 连续、key / 中英文名互不重复
        for (i, d) in defs.iter().enumerate() {
            assert_eq!(d.id as usize, i);
            assert!(d.key.starts_with("shader."), "{}", d.key);
            assert!(d.body.contains("vec4 effect(vec2 p, float t)"), "{}", d.key);
            assert!(d.world > 0.2 && d.dur >= 0.8, "{}", d.key);
            assert_eq!(crate::shader_fx::def(d.id).map(|x| x.key), Some(d.key));
        }
        let uniq: std::collections::HashSet<&str> = defs.iter().map(|d| d.body).collect();
        assert_eq!(uniq.len(), 25, "GLSL 函数体不能重复");

        let mut st = VfxState::new();
        st.categories = default_categories();
        st.cat_filter = 0;
        assert_eq!(auto_cat("着色器"), AutoCat::Shader);
        assert_eq!(auto_cat_source(AutoCat::Shader), Some(7));
        let shader_idx: Vec<usize> = st
            .effects
            .iter()
            .enumerate()
            .filter(|(_, e)| e.is_shader())
            .map(|(k, _)| k)
            .collect();
        assert_eq!(shader_idx.len(), 25);
        let ci = st.categories.iter().position(|c| c.name == "着色器").unwrap();
        assert_eq!(ci, 14);
        assert_eq!(st.cat_effect_count(ci), 25);
        assert_eq!(st.cat_comp_count(ci), 25, "每套着色器可作为一个整体组件");
        for &k in &shader_idx {
            assert!(st.effect_in_cat(ci, k));
            assert!(st.comp_in_cat(ci, k, 0));
            assert!(!st.effect_in_cat(9, k) && !st.effect_in_cat(10, k));
        }
        assert_eq!(st.visible_cats(0).last().copied(), Some(17));
        assert_eq!(st.visible_cats(1).last().copied(), Some(17));

        // 默认参数：用程序主色（不是外部贴图的白）、强度 1.4、细节 55%、扭曲 45%
        let shield = st.effects.iter().position(|e| e.key == "shader.energy_shield").unwrap();
        let p = effect_default_params(&st.effects[shield]);
        assert_eq!(p.color, st.effects[shield].color);
        assert!((p.brightness - 1.4).abs() < 1e-4);
        assert!((p.noise - 0.55).abs() < 1e-4);
        assert!((p.turbulence - 0.45).abs() < 1e-4);
        assert_eq!(p.blend, 0, "护盾默认加色");
        let lava = st.effects.iter().position(|e| e.key == "shader.lava_flow").unwrap();
        assert_eq!(effect_default_params(&st.effects[lava]).blend, 3, "熔岩默认正常混合");
        // 搜索词能命中「着色器 / glsl / shader」
        let toks = search_tokens("glsl");
        assert!(shader_idx.iter().any(|&k| effect_matches_tokens(&st.effects[k], &toks)));
        let toks_zh = search_tokens("着色器");
        assert!(shader_idx.iter().all(|&k| effect_matches_tokens(&st.effects[k], &toks_zh)));

        // 老分类文件没有「着色器」：读盘后自动补在末尾，并保留原有自定义分类
        let dir = std::env::temp_dir().join("trit-vfx-cat-s73");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("categories.toml");
        let old: Vec<VfxCategory> = default_categories()
            .into_iter()
            .filter(|c| c.name != "着色器")
            .chain(std::iter::once(VfxCategory {
                name: "角色技能".into(),
                comps: Vec::new(),
                effects: Vec::new(),
            }))
            .collect();
        save_categories_to(&path, &old).unwrap();
        let loaded = load_categories_from(&path);
        assert_eq!(loaded.last().map(|c| c.name.as_str()), Some("着色器"));
        assert!(loaded.iter().any(|c| c.name == "角色技能"));
        // 已有「着色器」时不重复追加
        save_categories_to(&path, &default_categories()).unwrap();
        let again = load_categories_from(&path);
        assert_eq!(again.iter().filter(|c| c.name == "着色器").count(), 1);
        assert_eq!(again.len(), 18);
        // 更老的分类文件（连 Godot / Unity / UE 都没有）：读盘后四类自动分类一起补齐
        let older: Vec<VfxCategory> = default_categories()
            .into_iter()
            .filter(|c| !matches!(auto_cat(&c.name), AutoCat::Shader | AutoCat::Godot | AutoCat::Unity | AutoCat::Unreal))
            .collect();
        save_categories_to(&path, &older).unwrap();
        let filled = load_categories_from(&path);
        for name in ["着色器", "Godot", "Unity", "UE"] {
            assert_eq!(filled.iter().filter(|c| c.name == name).count(), 1, "补齐 {name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn cats_track_count_raw(n_kinds: usize, track: usize) -> usize {
        (0..n_kinds)
            .map(|k| {
                paint::layers_of(k)
                    .iter()
                    .filter(|d| d.track as usize == track)
                    .count()
            })
            .sum()
    }

    fn cats_track_count(st: &VfxState, track: usize) -> usize {
        cats_track_count_raw(st.effects.len(), track)
    }

    #[test]
    fn custom_categories_add_rename_delete_assign_and_roundtrip() {
        let mut st = VfxState::new();
        st.categories = default_categories();
        st.cat_filter = 0;

        // 新建：新分类立刻选中；空分类在两个页签都可见（等着归类）
        let ci = st.add_category(" 角色技能 ").unwrap();
        assert_eq!(ci, 18);
        assert_eq!(st.categories[ci].name, "角色技能");
        assert_eq!(st.cat_filter, ci + 1);
        assert!(st.visible_cats(0).contains(&ci));
        assert!(st.visible_cats(1).contains(&ci));
        assert_eq!(st.cat_comp_count(ci), 0);
        // 空名 / 重名 / 超长截断
        assert!(st.add_category("   ").is_err());
        assert!(st.add_category("角色技能").is_err());
        assert_eq!(st.add_category("一二三四五六").map(|i| st.categories[i].name.clone()), Ok("一二三四".into()));

        // 归入 / 移出组件（跨特效混搭，随便分）；自动分类不接受手动改
        assert!(st.toggle_comp_cat(0, 0, 2).is_err());
        assert!(st.comp_in_cat(0, 0, 2), "光效轨道组件按轨道自动归类");
        let m = st.toggle_comp_cat(ci, 0, 2).unwrap(); // fire.effect::体积火团
        assert!(m.contains("归入"), "{m}");
        st.toggle_comp_cat(ci, 5, 1).unwrap(); // magic_circle.effect::外圈双环与刻度
        st.toggle_comp_cat(ci, 1, 2).unwrap(); // lightning.effect::落雷主干
        assert_eq!(st.cat_comp_count(ci), 3);
        assert!(st.comp_in_cat(ci, 0, 2) && st.comp_in_cat(ci, 5, 1) && !st.comp_in_cat(ci, 0, 3));
        // 归入 / 移出整套特效
        st.toggle_effect_cat(ci, 0).unwrap();
        st.toggle_effect_cat(ci, 5).unwrap();
        assert_eq!(st.cat_effect_count(ci), 2);
        assert!(st.effect_in_cat(ci, 0) && st.effect_in_cat(ci, 5) && !st.effect_in_cat(ci, 1));
        // 组件右键菜单：前两项添加 + 每个可自定义分类一项（轨道 / 引擎 / 像素自动分类不列）
        let items = st.comp_menu_items(0, 2);
        let custom_cats: Vec<usize> = (0..st.categories.len())
            .filter(|&i| auto_cat(&st.categories[i].name) == AutoCat::None)
            .collect();
        assert_eq!(items.len(), 2 + custom_cats.len());
        let ci_item = items
            .iter()
            .find(|it| it.label.contains("角色技能"))
            .expect("自定义分类应出现在右键菜单里");
        assert!(ci_item.checked && ci_item.label.contains("移出"));
        assert!(
            items.iter().all(|it| !it.label.contains("光效") && !it.label.contains("粒子")),
            "轨道自动分类不该出现在手动归类菜单里"
        );
        // 整套特效的拆分菜单也带自定义分类项
        let fxit = st.layer_menu_items(0);
        assert!(fxit.iter().any(|it| it.label.contains("移出「角色技能」") && it.checked));

        // 重命名：重名 / 空名被拒；正常改名
        assert!(st.rename_category(ci, "光效").is_err());
        assert!(st.rename_category(ci, " ").is_err());
        let r = st.rename_category(ci, "主角").unwrap();
        assert!(r.contains("主角"), "{r}");
        assert_eq!(st.categories[ci].name, "主角");

        // 切页签：组件 / 特效都有的分类保留选中；只有组件没有特效的分类切到总特效页自动回「全部」
        st.cat_filter = ci + 1;
        st.set_lib_tab(1);
        assert_eq!(st.cat_filter, ci + 1);
        st.cat_filter = 1; // 光效（只有组件）
        st.set_lib_tab(1);
        assert_eq!(st.cat_filter, 0);
        st.set_lib_tab(0);

        // 再点一次移出
        let m = st.toggle_comp_cat(ci, 0, 2).unwrap();
        assert!(m.contains("移出"), "{m}");
        assert_eq!(st.cat_comp_count(ci), 2);

        // 落盘 / 读回（临时目录）：改过的分类表完整往返
        let dir = std::env::temp_dir().join(format!("vfx-cats-{}", std::process::id()));
        let path = dir.join("vfx_categories.toml");
        save_categories_to(&path, &st.categories).unwrap();
        let back = load_categories_from(&path);
        assert_eq!(back, st.categories);
        // 没有文件 / 文件坏了 → 默认分类
        assert_eq!(load_categories_from(&dir.join("nope.toml")), default_categories());
        fs::write(&path, "这不是 toml [[[ ").unwrap();
        assert_eq!(load_categories_from(&path), default_categories());
        // 脏文件清洗：空名 / 重名 / 超长 / 不存在的组件编号被处理，字段缺省可用
        fs::write(
            &path,
            r#"
[[categories]]
name = "  治疗  "
comps = ["fire.effect::体积火团", "fire.effect::不存在的层", "fire.effect::体积火团", "bad"]
effects = ["fire.effect", "nope.effect", "fire.effect"]

[[categories]]
name = "治疗"

[[categories]]
name = ""

[[categories]]
name = "一二三四五六"

[[categories]]
name = "只有特效"
effects = ["snow.effect"]
"#,
        )
        .unwrap();
        let clean = load_categories_from(&path);
        assert_eq!(clean.len(), 7);
        assert_eq!(clean[0].name, "治疗");
        assert_eq!(clean[0].comps, vec!["fire.effect::体积火团"]);
        assert_eq!(clean[0].effects, vec!["fire.effect"]);
        assert_eq!(clean[1].name, "一二三四");
        assert_eq!(clean[2].comps.len(), 0);
        assert_eq!(clean[3].name, "着色器", "第 73 轮：老分类文件补上着色器自动分类");
        assert_eq!(clean[4].name, "Godot");
        assert_eq!(clean[5].name, "Unity");
        assert_eq!(clean[6].name, "UE");
        let _ = fs::remove_dir_all(&dir);

        // 删除：编号在后的分类选中位跟着前移；删除当前选中回「全部」
        st.cat_filter = ci + 1;
        let d = st.delete_category(ci).unwrap();
        assert!(d.contains("主角"), "{d}");
        assert_eq!(st.cat_filter, 0);
        assert_eq!(st.categories.len(), 19, "默认 18 个 + 截断名那个「一二三四」");
        st.delete_category(st.cat_index_by_name("一二三四").unwrap()).unwrap();
        assert_eq!(st.categories.len(), 18);
        st.cat_filter = 5; // 原本指向「爆炸」（下标 4），删掉下标 1 后应指向「雷电」→ 下标 4
        st.delete_category(1).unwrap();
        assert_eq!(st.cat_filter, 4);
        assert!(st.delete_category(99).is_err());
    }

    #[test]
    fn component_card_only_shows_name_and_menus_do_not_prefix_kind() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        // 组件右键菜单标题相关：组件名不再带「火焰 · 」之类前缀（数据层只有层名）
        assert_eq!(paint::layers_of(0)[2].name, "体积火团");
        assert_eq!(st.clips[2].layer_name(false), "体积火团");
        let msgs = st.layer_menu_items(0);
        assert!(msgs.iter().all(|it| !it.label.contains("轨")), "拆分菜单里不该再出现「光效轨」字样");
        let cmenu = st.comp_menu_items(0, 2);
        // 菜单项只有「添加到…」与「归入 / 移出『分类名』」，没有「火焰 · 体积火团」「光效轨」这种拼接前缀
        assert!(cmenu
            .iter()
            .all(|it| !it.label.contains("轨") && !it.label.contains("火焰 ·")));
        assert!(cmenu[0].label.starts_with("添加到播放头"));
    }

    #[test]
    fn color_grade_writes_back_per_clip_and_roundtrips_in_presets() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        // 没选中片段：整体调色写到当前特效的全部片段
        st.color = [80, 200, 255];
        st.hue = 30.0;
        st.sat = 1.4;
        st.warm = 0.5;
        st.write_sliders_to_clips();
        assert!(st
            .clips
            .iter()
            .all(|c| c.params.color == [80, 200, 255]
                && (c.params.hue - 30.0).abs() < 1e-6
                && (c.params.sat - 1.4).abs() < 1e-6
                && (c.params.warm - 0.5).abs() < 1e-6));
        // 选中一个片段：只改它（主色改成红 + 色相偏移 120° → 绿）
        st.selected_clip = Some(1);
        st.color = [255, 60, 40];
        st.hue = 120.0;
        st.sat = 1.0;
        st.warm = 0.0;
        st.write_sliders_to_clips();
        let g = st.clips[1].params.graded();
        assert!(g[1] > g[0] && g[1] > g[2], "红绕 120° 后应以绿为主：{g:?}");
        assert_eq!(st.clips[0].params.color, [80, 200, 255], "其他片段不受影响");
        assert!((st.clips[0].params.hue - 30.0).abs() < 1e-6);

        // 片段参数载入滑块 → 快照一致，再写回不丢调色
        let p = st.clips[1].params.clone();
        st.load_sliders_from(&p);
        assert_eq!(st.snapshot().color, [255, 60, 40]);
        assert!((st.snapshot().hue - 120.0).abs() < 1e-6);
        st.write_sliders_to_clips();
        assert_eq!(st.clips[1].params.graded(), g);

        // 预设带上调色往返
        let pr = VfxPreset::from_state("绿火", &st);
        assert_eq!(pr.color, Some([255, 60, 40]));
        let mut st2 = VfxState::new();
        st2.apply_preset(&pr);
        assert_eq!(st2.color, [255, 60, 40]);
        assert!((st2.hue - 120.0).abs() < 1e-6);

        // 旧版预设（没有调色字段）照常读入，调色保持原样
        let dir = std::env::temp_dir().join(format!("trit-vfx-color-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vfx_presets.toml");
        let old = "[[presets]]\nname = \"旧预设\"\nshape = 1\nradius = 0.3\nrate = 60.0\nlifetime = 0.8\nspeed_p = 2.0\nsize = 0.1\ncount = 100.0\nbrightness = 1.2\nnoise = 0.3\nturbulence = 0.2\ngravity = -0.3\ntrail = 0.3\n";
        fs::write(&path, old).unwrap();
        let loaded = load_user_presets_from(&path);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].hue, 0.0);
        assert_eq!(loaded[0].sat, 1.0);
        assert_eq!(loaded[0].warm, 0.0);
        assert_eq!(loaded[0].color, None);
        let mut st3 = VfxState::new();
        st3.color = [64, 220, 190];
        st3.apply_preset(&loaded[0]);
        assert_eq!(st3.color, [64, 220, 190], "旧预设不改主色");
        assert_eq!(st3.sat, 1.0);
        let _ = fs::remove_dir_all(&dir);
    }

    // ── 第 29 轮：撤销 / 重做 ──

    #[test]
    fn undo_redo_covers_timeline_edits() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        assert_eq!(st.undo_len(), 0);
        // 打开另一个特效 = 一步
        st.select(2);
        assert_eq!(st.undo_len(), 1);
        assert_eq!(st.undo_label(), Some("打开「爆炸」"));
        let n_expl = st.clips.len();
        // 加组件
        st.time = 0.5;
        let idx = st.add_component(0, 0, 0.5); // 火焰 · 烟柱
        assert_eq!(st.clips.len(), n_expl + 1);
        assert_eq!(st.undo_label(), Some("添加组件「烟柱」"));
        // 删除选中（刚加的）
        st.delete_selected().unwrap();
        assert_eq!(st.clips.len(), n_expl);
        assert_eq!(st.undo_label(), Some("删除组件「烟柱」"));
        // 撤销删除 → 回来且被选中
        assert_eq!(st.undo(), "已撤销：删除组件「烟柱」");
        assert_eq!(st.clips.len(), n_expl + 1);
        assert_eq!(st.selected_clip, Some(idx));
        // 重做删除 → 又没了
        assert_eq!(st.redo(), "已重做：删除组件「烟柱」");
        assert_eq!(st.clips.len(), n_expl);
        assert_eq!(st.undo_label(), Some("删除组件「烟柱」"));
        // 继续撤销：添加 → 打开爆炸 → 栈空
        assert_eq!(st.undo(), "已撤销：删除组件「烟柱」");
        assert_eq!(st.clips.len(), n_expl + 1);
        assert_eq!(st.undo(), "已撤销：添加组件「烟柱」");
        assert_eq!(st.clips.len(), n_expl);
        assert_eq!(st.undo(), "已撤销：打开「爆炸」");
        assert_eq!(st.selected, 0);
        assert_eq!(st.clips.len(), paint::layers_of(0).len());
        assert_eq!(st.undo(), "没有可撤销的操作");
        // 重做：打开爆炸 → 添加烟柱 → 删除烟柱 → 栈空
        assert_eq!(st.redo_len(), 3);
        assert_eq!(st.redo(), "已重做：打开「爆炸」");
        assert_eq!(st.selected, 2);
        assert_eq!(st.redo(), "已重做：添加组件「烟柱」");
        assert_eq!(st.clips.len(), n_expl + 1);
        assert_eq!(st.redo(), "已重做：删除组件「烟柱」");
        assert_eq!(st.clips.len(), n_expl);
        assert_eq!(st.redo(), "没有可重做的操作");
    }

    #[test]
    fn undo_covers_split_duplicate_move_clear_layer_and_drag() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        let base = st.clips.len(); // 火焰整层 8 段
        // 分割（播放头 0.4 s 落在「地面光晕」0–2.4 s 内）
        st.selected_clip = Some(1);
        st.time = 0.4;
        st.split_selected().unwrap();
        assert_eq!(st.clips.len(), base + 1);
        assert_eq!(st.undo_label(), Some("分割组件「地面光晕」"));
        // 复制
        let r = st.duplicate_selected().unwrap();
        assert!(r.contains("已复制组件"), "{r}");
        assert_eq!(st.clips.len(), base + 2);
        assert!(st.undo_label().unwrap().starts_with("复制组件「"));
        // 移到播放头
        st.time = 1.5;
        st.move_selected_to_playhead().unwrap();
        assert_eq!(st.undo_label(), Some("移到播放头"));
        let moved_start = st.clips[st.selected_clip.unwrap()].start;
        assert!((moved_start - 1.5).abs() < 1e-6);
        // 原地再移一次 → 不算一步
        let n = st.undo_len();
        st.move_selected_to_playhead().unwrap();
        assert_eq!(st.undo_len(), n);
        // 删除整层「白热内核」
        let removed = st.delete_layer(0, 3);
        assert_eq!(removed, 1);
        assert_eq!(st.undo_label(), Some("删除整层「白热内核」"));
        st.undo();
        assert_eq!(st.clips.iter().filter(|c| c.kind == 0 && c.layer == 3).count(), 1);
        // 拖动：drag_before 有改动才记
        st.drag_before = Some(st.undo_snapshot("拖动片段"));
        st.clips[0].start += 0.5;
        st.finish_drag();
        assert_eq!(st.undo_label(), Some("拖动片段"));
        let n = st.undo_len();
        st.drag_before = Some(st.undo_snapshot("拖动片段"));
        st.finish_drag(); // 没动
        assert_eq!(st.undo_len(), n);
        // 清空 → 撤销清空
        let cleared = st.clear_timeline();
        assert!(cleared > 0);
        assert_eq!(st.undo_label(), Some("清空时间线"));
        st.undo();
        assert_eq!(st.clips.len(), base + 2);
        assert_eq!(st.clear_timeline(), base + 2);
        assert_eq!(st.clear_timeline(), 0, "空时间线再清空不算一步");
        assert_eq!(st.undo_label(), Some("清空时间线"));
    }

    #[test]
    fn undo_cap_redo_cleared_by_new_edit_and_params_merge() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        // 参数滑块连续写回合并成一步
        st.color = [10, 20, 30];
        st.write_sliders_to_clips();
        assert_eq!(st.undo_len(), 1);
        assert_eq!(st.undo_label(), Some("调参数"));
        st.hue = 45.0;
        st.write_sliders_to_clips();
        assert_eq!(st.undo_len(), 1, "700ms 内连续调参应合并");
        // 假装上次调参是 2 秒前 → 新记一步
        st.last_param_undo = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        st.sat = 1.5;
        st.write_sliders_to_clips();
        assert_eq!(st.undo_len(), 2);
        // 撤销一次回到第二次调参之前（色相 45 / 饱和 1）
        st.undo();
        assert_eq!(st.clips[0].params.sat, 1.0);
        assert_eq!(st.clips[0].params.hue, 45.0);
        // 新操作清空重做栈
        st.add_component(1, 0, 0.0);
        assert_eq!(st.redo_len(), 0);
        assert_eq!(st.redo(), "没有可重做的操作");
        // 参数撤销后滑块跟着片段走
        assert_eq!(st.hue, 45.0);
        // 只是点选片段（把它的参数载入滑块再写回）不记撤销步
        let mut st3 = VfxState::new();
        st3.split_all_layers_for_test();
        st3.selected_clip = Some(2);
        let p = st3.clips[2].params.clone();
        st3.load_sliders_from(&p);
        st3.write_sliders_to_clips();
        assert_eq!(st3.undo_len(), 0, "点选片段本身不该记一步「调参数」");
        // 栈上限：最多留 VFX_UNDO_MAX 步
        let mut st2 = VfxState::new();
        for k in 0..90 {
            st2.time = 0.1 * (k as f32 % 10.0);
            st2.add_component(0, 0, st2.time);
        }
        assert_eq!(st2.undo_len(), VFX_UNDO_MAX);
        assert_eq!(st2.clips.len(), 1 + 90, "初始 1 个整套片段 + 新加 90 个组件");
    }

    // ── 第 30 轮：移动 / 缩放 / 复制 ──

    #[test]
    fn duplicate_selected_offset_copies_and_shifts_sideways() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        let base = st.clips.len();
        // 没选片段 → 给中文提示，不改数据
        let err = st.duplicate_selected_offset(1.2).unwrap_err();
        assert!(err.contains("复制到旁边"), "{err}");
        assert_eq!(st.clips.len(), base);
        assert_eq!(st.undo_len(), 0);
        // 选一段再复制：同一时间点、同一层、X 往右错开 1.2 m，并选中副本
        st.selected_clip = Some(1);
        let src = st.clips[1].clone();
        let msg = st.duplicate_selected_offset(1.2).unwrap();
        assert!(msg.contains("已复制") && msg.contains("+1.20 m"), "{msg}");
        assert_eq!(st.clips.len(), base + 1);
        assert_eq!(st.undo_len(), 1);
        assert!(st.undo_label().unwrap().starts_with("复制组件「"));
        let k = base;
        let dup = st.clips[k].clone();
        assert_eq!(dup.start, src.start);
        assert_eq!(dup.dur, src.dur);
        assert_eq!(dup.kind, src.kind);
        assert_eq!(dup.layer, src.layer);
        assert_eq!(dup.offset, src.offset);
        assert!((dup.params.ox - (src.params.ox + 1.2)).abs() < 1e-5);
        assert_eq!(dup.params.oz, src.params.oz);
        assert_eq!(dup.params.scale, src.params.scale);
        assert_eq!(st.selected_clip, Some(k));
        // 撤销 → 副本消失、选中回到原来那段
        st.undo();
        assert_eq!(st.clips.len(), base);
        assert_eq!(st.selected_clip, Some(1));
        // 重做 → 副本回来
        st.redo();
        assert_eq!(st.clips.len(), base + 1);
        // 原片段已在 X=4.5：再往右错开会被封顶在 5.0
        st.clips[1].params.ox = 4.5;
        st.selected_clip = Some(1);
        st.duplicate_selected_offset(1.2).unwrap();
        assert_eq!(st.clips.last().unwrap().params.ox, 5.0);
    }

    #[test]
    fn clip_transform_roundtrips_through_sliders_docs_and_undo() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.selected_clip = Some(0);
        let p = st.clips[0].params;
        st.load_sliders_from(&p);
        assert_eq!((st.ox, st.oz, st.scale), (0.0, 0.0, 1.0), "载入默认片段：居中、原大小");
        // 右侧卡片改数值 → 写回选中片段（其它片段不动）
        st.ox = 1.75;
        st.oz = -0.5;
        st.scale = 1.8;
        st.write_sliders_to_clips();
        assert_eq!(st.clips[0].params.ox, 1.75);
        assert_eq!(st.clips[0].params.oz, -0.5);
        assert_eq!(st.clips[0].params.scale, 1.8);
        assert_eq!(st.clips[1].params.ox, 0.0, "只改选中的组件");
        assert_eq!(st.undo_label(), Some("调参数"));
        // 存档往返：位置 / 大小跟着片段写进文档再读回
        let docs = st.clip_docs();
        assert_eq!(docs[0].params.ox, 1.75);
        assert_eq!(docs[0].params.oz, -0.5);
        assert_eq!(docs[0].params.scale, 1.8);
        let mut st2 = VfxState::new();
        st2.clips_from_docs(&docs);
        assert_eq!(st2.clips.len(), st.clips.len());
        assert_eq!(st2.clips[0].params.ox, 1.75);
        assert_eq!(st2.clips[0].params.oz, -0.5);
        assert_eq!(st2.clips[0].params.scale, 1.8);
        // 缺字段的旧档 → 回退居中、原大小；越界值被夹回范围
        let mut old = docs.clone();
        old[0].params = editor_core::project::VfxParamsDoc::default();
        st2.clips_from_docs(&old);
        assert_eq!(st2.clips[0].params.ox, 0.0);
        assert_eq!(st2.clips[0].params.oz, 0.0);
        assert_eq!(st2.clips[0].params.scale, 1.0);
        let mut wild = docs.clone();
        wild[0].params.ox = 99.0;
        wild[0].params.oz = -99.0;
        wild[0].params.scale = 0.01;
        st2.clips_from_docs(&wild);
        assert_eq!(st2.clips[0].params.ox, 5.0);
        assert_eq!(st2.clips[0].params.oz, -5.0);
        assert_eq!(st2.clips[0].params.scale, 0.25);
        // 没选中片段 → 写回当前特效全部片段（别的特效不动）；假装上次调参是 2 秒前，独立记一步
        st.selected_clip = None;
        st.last_param_undo = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        st.ox = -2.0;
        st.oz = 0.25;
        st.scale = 0.75;
        st.write_sliders_to_clips();
        let mine: Vec<_> = st.clips.iter().filter(|c| c.kind == st.selected).collect();
        assert!(mine.len() > 1);
        assert!(mine.iter().all(|c| c.params.ox == -2.0 && c.params.oz == 0.25 && c.params.scale == 0.75));
        assert!(st.clips.iter().filter(|c| c.kind != st.selected).all(|c| c.params.ox == 0.0));
        // 撤销 → 回到只改过第 0 段的状态，滑块跟着还原后的片段走
        st.undo();
        assert_eq!(st.clips[0].params.ox, 1.75);
        assert_eq!(st.clips[0].params.oz, -0.5);
        assert_eq!(st.clips[0].params.scale, 1.8);
        assert_eq!(st.clips[1].params.ox, 0.0);
        assert_eq!(st.ox, 1.75);
        assert_eq!(st.oz, -0.5);
        assert_eq!(st.scale, 1.8);
    }

    #[test]
    fn stage_px_to_ground_moves_towards_pixel_direction() {
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(700.0, 400.0));
        // 往右拖 → 地面 X 增大（往远处看右前方），Z 略减
        let (wx, wz) = crate::vfx_render::stage_px_to_ground(rect, crate::vfx_render::VfxCam::DEFAULT, 40.0, 0.0, 0.0, 0.0, 1.0);
        assert!(wx > 0.0, "dx>0 应往右：{wx}");
        assert!(wz < 0.0 && wz.abs() < wx, "dx>0 略转向镜头：{wz}");
        // 往上拖（dy<0）→ 沿视线往前（远离镜头，Z 增大）
        let (wx2, wz2) = crate::vfx_render::stage_px_to_ground(rect, crate::vfx_render::VfxCam::DEFAULT, 0.0, -40.0, 0.0, 0.0, 1.0);
        assert!(wz2 > 0.0 && wx2 > 0.0, "dy<0 应往远处：({wx2},{wz2})");
        // 往下拖 → 往镜头这边来
        let (_, wz3) = crate::vfx_render::stage_px_to_ground(rect, crate::vfx_render::VfxCam::DEFAULT, 0.0, 40.0, 0.0, 0.0, 1.0);
        assert!(wz3 < 0.0, "dy>0 应靠近镜头：{wz3}");
        // 缩放倍率只略微抬高锚点高度（0.3 m × 倍率）：换算按像素深度走，方向不变、量级基本一致
        let (wx4, wz4) = crate::vfx_render::stage_px_to_ground(rect, crate::vfx_render::VfxCam::DEFAULT, 40.0, 0.0, 0.0, 0.0, 2.0);
        assert!(wx4 > 0.0 && wz4 < 0.0, "放大后方向不变：({wx4},{wz4})");
        assert!((wx4 - wx).abs() < wx * 0.1 && (wz4 - wz).abs() < wz.abs() * 0.1, "({wx4},{wz4}) vs ({wx},{wz})");
        // 零位移换算也是零
        let (zx, zz) = crate::vfx_render::stage_px_to_ground(rect, crate::vfx_render::VfxCam::DEFAULT, 0.0, 0.0, 1.0, -1.0, 1.0);
        assert!(zx.abs() < 1e-6 && zz.abs() < 1e-6);
    }

    #[test]
    fn timeline_zoom_pan_maps_clips_into_view_and_fits() {
        let mut st = VfxState::new();
        st.clear_timeline();
        let i = st.add_component(0, 0, 0.0);
        st.clips[i].start = 0.0;
        st.clips[i].dur = 1.0;
        let j = st.add_component(0, 0, 1.0);
        st.clips[j].start = 1.0;
        st.clips[j].dur = 1.0;
        let dur = st.timeline_duration();
        assert!((dur - 2.0).abs() < 1e-4, "{dur}");
        let area = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(900.0, 240.0));
        // 1×：整条铺满，第一条从最左开始，第二条正好在中间
        let g0 = tl_geom(area, dur, &st.clips, 0.0, st.tl_view_span());
        let r0 = g0.clip_rects.iter().find(|(k, _)| *k == i).unwrap().1;
        let r1 = g0.clip_rects.iter().find(|(k, _)| *k == j).unwrap().1;
        assert!((r0.left() - g0.x0).abs() < 0.5);
        assert!((r0.width() - g0.ww * 0.5).abs() < 0.5, "{}", r0.width());
        assert!((r1.left() - (g0.x0 + g0.ww * 0.5)).abs() < 0.5);
        // 4×（锚点 0 = 左边缘）：可视 0–0.5 s → 第一条拉宽 4 倍，第二条被推到屏外
        st.tl_zoom_to(4.0, 0.0);
        assert!((st.tl_zoom - 4.0).abs() < 1e-5);
        assert!(st.tl_view.abs() < 1e-5);
        assert!((st.tl_view_span() - 0.5).abs() < 1e-5);
        let g1 = tl_geom(area, dur, &st.clips, st.tl_view, st.tl_view_span());
        let r0 = g1.clip_rects.iter().find(|(k, _)| *k == i).unwrap().1;
        let r1 = g1.clip_rects.iter().find(|(k, _)| *k == j).unwrap().1;
        assert!((r0.width() - g1.ww * 2.0).abs() < 1.0, "{}", r0.width());
        assert!(r1.left() > g1.x0 + g1.ww + 0.5, "第二条已在可视区右侧外面");
        // 4×（锚点 1 = 右边缘）：从 1× 重新放大到右边缘 → 可视 1.5–2.0 s，第一条在屏外左边，第二条从屏外拖到右边
        st.tl_zoom_fit();
        st.tl_zoom_to(4.0, 1.0);
        assert!((st.tl_view - 1.5).abs() < 1e-5, "{}", st.tl_view);
        let g2 = tl_geom(area, dur, &st.clips, st.tl_view, st.tl_view_span());
        let r1 = g2.clip_rects.iter().find(|(k, _)| *k == j).unwrap().1;
        assert!((r1.left() - (g2.x0 - g2.ww)).abs() < 1.0, "{}", r1.left());
        assert!((r1.right() - (g2.x0 + g2.ww)).abs() < 1.0, "{}", r1.right());
        // 平移夹回：可视区不能跑到总时长外面
        st.tl_view = 99.0;
        st.clamp_tl_view();
        assert!((st.tl_view - 1.5).abs() < 1e-5);
        st.tl_view = -5.0;
        st.clamp_tl_view();
        assert!(st.tl_view.abs() < 1e-5);
        // 放大 / 缩小 / 适应
        st.tl_zoom_fit();
        assert_eq!((st.tl_zoom, st.tl_view), (1.0, 0.0));
        st.tl_zoom_by(2.0, Some(1.0));
        assert!((st.tl_zoom - 2.0).abs() < 1e-5 && (st.tl_view - 1.0).abs() < 1e-5);
        st.tl_zoom_by(2.0, Some(1.0));
        assert!((st.tl_zoom - 4.0).abs() < 1e-5 && (st.tl_view - 1.5).abs() < 1e-5);
        st.tl_zoom_by(0.1, None);
        assert!((st.tl_zoom - 1.0).abs() < 1e-5, "最小 1×");
        assert!(st.tl_view.abs() < 1e-5, "缩回 1× 时回到开头");
    }

    #[test]
    fn multi_select_toggle_all_delete_and_undo_restore() {
        let mut st = VfxState::new();
        st.clear_timeline();
        for k in 0..3 {
            st.add_component(0, 0, k as f32 * 0.5);
        }
        assert_eq!(st.clips.len(), 3);
        st.select_only(0);
        assert_eq!(st.selected_list(), vec![0]);
        st.toggle_select(2);
        assert_eq!(st.selected_list(), vec![0, 2]);
        assert_eq!(st.selected_clip, Some(2));
        st.toggle_select(2);
        assert_eq!(st.selected_list(), vec![0]);
        st.select_many(vec![0, 1, 2], Some(1));
        assert_eq!(st.selected_list(), vec![0, 1, 2]);
        assert_eq!(st.selected_clip, Some(1));
        // 删除整组 → 一步撤销回来，选中也回来
        let msg = st.delete_selected().unwrap();
        assert!(msg.contains("3 个片段"), "{msg}");
        assert!(st.clips.is_empty());
        assert!(st.selected_list().is_empty());
        let u = st.undo();
        assert!(u.contains("删除"), "{u}");
        assert_eq!(st.clips.len(), 3);
        assert_eq!(st.selected_list(), vec![0, 1, 2]);
        // 全选 / 取消
        st.clear_selection();
        assert_eq!(st.select_all(), 3);
        assert_eq!(st.selected_list(), vec![0, 1, 2]);
        st.toggle_select(1);
        assert_eq!(st.selected_list(), vec![0, 2]);
        assert_eq!(st.selected_clip, Some(2), "取消后主选中落到剩下最后一个");
    }

    #[test]
    fn duplicate_array_supports_row_column_ring_and_single_undo() {
        let mut st = VfxState::new();
        st.clear_timeline();
        let i = st.add_component(0, 0, 0.0);
        st.clips[i].params.ox = 0.0;
        st.clips[i].params.oz = 0.0;
        st.select_only(i);
        let base = st.clips.len();
        let msg = st.duplicate_array(3, ArrayLayout::Row, 0.0).unwrap();
        assert!(msg.contains("一排"), "{msg}");
        assert_eq!(st.clips.len(), base + 3);
        let xs: Vec<f32> = st.clips[base..].iter().map(|c| c.params.ox).collect();
        assert!(xs[0] > 0.0 && xs[1] > xs[0] && xs[2] > xs[1], "往右等间距：{xs:?}");
        let d1 = xs[1] - xs[0];
        let d2 = xs[2] - xs[1];
        assert!((d1 - d2).abs() < 0.011, "等间距：{d1} vs {d2}");
        assert!(st.clips[base..].iter().all(|c| c.params.oz == 0.0));
        assert_eq!(st.selected_list(), vec![base, base + 1, base + 2]);
        assert_eq!(st.selected_clip, Some(base + 2));
        // 一步撤销：3 个副本一起回去
        let u = st.undo();
        assert!(u.contains("3 份"), "{u}");
        assert_eq!(st.clips.len(), base);
        // 纵列：沿 Z 增加
        let msg = st.duplicate_array(2, ArrayLayout::Column, 0.0).unwrap();
        assert!(msg.contains("纵列"), "{msg}");
        let zs: Vec<f32> = st.clips[base..].iter().map(|c| c.params.oz).collect();
        assert!(zs[0] > 0.0 && zs[1] > zs[0], "往里等间距：{zs:?}");
        assert!(st.clips[base..].iter().all(|c| c.params.ox == 0.0));
        st.undo();
        // 环形：4 份围绕圆心（原组件）等半径
        let msg = st.duplicate_array(4, ArrayLayout::Ring, 0.0).unwrap();
        assert!(msg.contains("环形"), "{msg}");
        let rs: Vec<f32> = st.clips[base..]
            .iter()
            .map(|c| (c.params.ox * c.params.ox + c.params.oz * c.params.oz).sqrt())
            .collect();
        for r in &rs {
            assert!(*r > 0.3, "离圆心有距离：{rs:?}");
        }
        assert!(rs.iter().all(|r| (r - rs[0]).abs() < 0.05), "等半径：{rs:?}");
        // 份数夹回 1–12
        st.undo();
        let msg = st.duplicate_array(99, ArrayLayout::Row, 0.0).unwrap();
        assert!(msg.contains("12 份"), "{msg}");
        assert_eq!(st.clips.len(), base + 12);
    }

    #[test]
    fn blend_and_highlight_roundtrip_through_sliders_docs_and_undo() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.selected_clip = Some(0);
        st.selected_clips = vec![0];
        let p = st.clips[0].params;
        st.load_sliders_from(&p);
        assert_eq!((st.blend, st.hi_amt), (0, 0.0));
        st.blend = 2;
        st.hi = [120, 200, 255];
        st.hi_amt = 0.75;
        st.write_sliders_to_clips();
        assert_eq!(st.clips[0].params.blend, 2);
        assert_eq!(st.clips[0].params.hi, [120, 200, 255]);
        assert!((st.clips[0].params.hi_amt - 0.75).abs() < 1e-6);
        assert_eq!(st.clips[1].params.blend, 0, "只改选中的组件");
        // 存档往返
        let docs = st.clip_docs();
        let mut st2 = VfxState::new();
        st2.clips_from_docs(&docs);
        assert_eq!(st2.clips[0].params.blend, 2);
        assert_eq!(st2.clips[0].params.hi, [120, 200, 255]);
        assert!((st2.clips[0].params.hi_amt - 0.75).abs() < 1e-6);
        // 越界夹回
        let mut wild = docs.clone();
        wild[0].params.blend = 9;
        wild[0].params.hi_amt = 3.5;
        st2.clips_from_docs(&wild);
        assert_eq!(st2.clips[0].params.blend, 1, "9 & 3 = 1");
        assert!((st2.clips[0].params.hi_amt - 1.0).abs() < 1e-6);
        // 撤销回到改之前
        let u = st.undo();
        assert!(u.contains("调参数"), "{u}");
        assert_eq!(st.clips[0].params.blend, 0);
        assert_eq!(st.clips[0].params.hi, paint::DEFAULT_HI);
        assert_eq!(st.clips[0].params.hi_amt, 0.0);
        // hi_color：0 用原色 · 1 全换高光色 · 0.5 取中间
        let mut pp = st.clips[0].params;
        pp.hi = [120, 200, 255];
        pp.hi_amt = 0.0;
        assert_eq!(pp.hi_color([255, 150, 60]), [255, 150, 60]);
        pp.hi_amt = 1.0;
        assert_eq!(pp.hi_color([255, 150, 60]), [120, 200, 255]);
        pp.hi_amt = 0.5;
        let m = pp.hi_color([255, 150, 60]);
        assert!(m[0] >= 180 && m[0] <= 195 && m[1] >= 170 && m[1] <= 182 && m[2] >= 150 && m[2] <= 165, "{m:?}");
        assert_eq!(paint::BLEND_NAMES, ["加色", "滤色", "叠加", "正常"]);
    }

    #[test]
    fn snap_helpers_align_group_edges_and_trim_edges() {
        let mut st = VfxState::new();
        st.clear_timeline();
        let a = st.add_component(0, 0, 0.0);
        st.clips[a].start = 0.0;
        st.clips[a].dur = 1.0;
        let b = st.add_component(1, 0, 2.0);
        st.clips[b].start = 2.0;
        st.clips[b].dur = 1.0;
        // 把 b 往左拖到 1.04 附近（左边缘快贴到 a 的右边缘 1.0）→ 吸到正好 1.0
        let group = vec![(b, 2.0f32, 1.0f32)];
        let (dt, snap) = snap_group_dt(&st.clips, &group, (2.0, 1.0), -0.96, 0.3, 0.1);
        assert!((dt - (-1.0)).abs() < 1e-5, "dt={dt}");
        assert!((snap.unwrap() - 1.0).abs() < 1e-5);
        // 离得远（0.5 s 外）→ 不吸，原样返回
        let (dt2, snap2) = snap_group_dt(&st.clips, &group, (2.0, 1.0), -0.4, 0.3, 0.1);
        assert!((dt2 - (-0.4)).abs() < 1e-6);
        assert!(snap2.is_none());
        // 播放头也算吸附对象
        let (dt3, snap3) = snap_group_dt(&st.clips, &group, (2.0, 1.0), -0.47, 1.5, 0.1);
        assert!((dt3 - (-0.5)).abs() < 1e-5, "左边缘 1.53 贴播放头 1.5 → dt={dt3}");
        assert!((snap3.unwrap() - 1.5).abs() < 1e-5);
        // 整组一起挪：a 和 b 各走 -1.0，a 夹在 0 不越界
        let group2 = vec![(a, 0.0f32, 1.0f32), (b, 2.0f32, 1.0f32)];
        apply_group_dt(&mut st.clips, &group2, -1.0, 10.0);
        assert_eq!(st.clips[a].start, 0.0);
        assert_eq!(st.clips[b].start, 1.0);
        // 裁剪边吸附：拖 b 右边缘到 2.98 → 贴播放头 3.0（阈值内）
        let (nt, s2) = snap_edge_t(&st.clips, b, 2.98, 3.0, 0.05);
        assert!((nt - 3.0).abs() < 1e-5 && s2 == Some(3.0));
        // 没得吸 → 落回 0.02 s 栅格
        let (nt2, s3) = snap_edge_t(&st.clips, b, 2.508, 9.0, 0.01);
        assert!((nt2 - 2.5).abs() < 1e-5, "{nt2}");
        assert!(s3.is_none());
    }

    #[test]
    fn viewport_pick_hits_clips_and_cycles_through_overlapping_layers() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        let rc = st.render_clips();
        assert!(rc.len() >= 2);
        let rect = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(900.0, 520.0));
        let t = 0.4;
        // 视口外不命中
        assert!(crate::vfx_render::vfx_pick_clip(rect, &rc, t, egui::pos2(-5.0, 10.0), None, crate::vfx_render::VfxCam::DEFAULT).is_none());
        // 片段时间外不命中
        assert!(crate::vfx_render::vfx_pick_clip(rect, &rc, 99.0, rect.center(), None, crate::vfx_render::VfxCam::DEFAULT).is_none());
        // 扫一遍视口找重叠点：同一点再点一次要轮换到另一个组件
        let mut found: Option<(usize, usize, egui::Pos2)> = None;
        let mut y = rect.top() + 10.0;
        while y < rect.bottom() - 6.0 && found.is_none() {
            let mut x = rect.left() + 10.0;
            while x < rect.right() - 6.0 {
                let ptr = egui::pos2(x, y);
                if let Some((i, r)) = crate::vfx_render::vfx_pick_clip(rect, &rc, t, ptr, None, crate::vfx_render::VfxCam::DEFAULT) {
                    assert!(r.width() >= 28.0 && r.height() >= 8.0, "命中框太小：{r:?}");
                    if let Some((j, _)) =
                        crate::vfx_render::vfx_pick_clip(rect, &rc, t, ptr, Some(i), crate::vfx_render::VfxCam::DEFAULT)
                    {
                        if j != i {
                            found = Some((i, j, ptr));
                            break;
                        }
                    }
                }
                x += 9.0;
            }
            y += 9.0;
        }
        let (i, j, ptr) = found.expect("默认时间线里有多层重叠的组件，应能找到一个点：点中 i 再点轮换到 j≠i");
        assert_ne!(i, j);
        // 一直点下去会在候选集里循环，最终回到起点
        let mut cur = i;
        let mut back = false;
        for _ in 0..rc.len() {
            match crate::vfx_render::vfx_pick_clip(rect, &rc, t, ptr, Some(cur), crate::vfx_render::VfxCam::DEFAULT) {
                Some((n, _)) => {
                    cur = n;
                    if cur == i {
                        back = true;
                        break;
                    }
                }
                None => break,
            }
        }
        assert!(back, "同一点连续点击应循环轮换回起点");
    }

    // ── 第 56 轮：主界面分层（隐藏 / 孤立 / 只切这一层）──

    #[test]
    fn layer_hide_and_isolate_filter_render_clips() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        assert!(st.clips.len() >= 3);
        let (k0, l0) = (st.clips[0].kind, st.clips[0].layer);
        let (k1, l1) = (st.clips[1].kind, st.clips[1].layer);
        assert!(st.layer_visible(k0, l0));
        assert!(st.set_layer_hidden(k0, l0, true));
        assert!(!st.set_layer_hidden(k0, l0, true), "重复隐藏不应产生重复记录");
        assert!(st.layer_hidden(k0, l0));
        let rc = st.render_clips();
        assert!(rc[0].hidden, "隐藏层在 render_clips 里必须标记 hidden");
        assert!(!rc[1].hidden);
        assert_eq!(st.hidden_layers.len(), 1, "重复隐藏同一层只保留一条");
        // 孤立另一层：只显示那一层；隐藏层仍优先保持隐藏
        assert!(st.isolate_layer_only(k1, l1));
        assert!(st.layer_visible(k1, l1));
        assert!(!st.layer_visible(k0, l0));
        let rc = st.render_clips();
        let vis: Vec<usize> = rc
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.hidden)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(vis, vec![1], "孤立第 2 层时只渲染该层");
        // 孤立层被右键隐藏 → 自动解除孤立，其余未隐藏层恢复显示
        assert!(st.toggle_layer_hidden(k1, l1));
        assert!(st.isolate_layer.is_none());
        assert!(!st.layer_visible(k1, l1));
        assert!(st.layer_visible(st.clips[2].kind, st.clips[2].layer));
        // 显示全部：隐藏与孤立都清掉
        assert!(st.clear_layer_view_filter());
        assert!(st.layer_visible(k0, l0) && st.layer_visible(k1, l1));
        assert!(st.hidden_layers.is_empty() && st.isolate_layer.is_none());
        assert!(!st.clear_layer_view_filter(), "没有过滤时显示全部不该报变化");
    }

    #[test]
    fn layer_boxes_and_pick_any_include_hidden_layers() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        let hidden_i = st.clips.len() - 1;
        let (k0, l0) = (st.clips[hidden_i].kind, st.clips[hidden_i].layer);
        st.set_layer_hidden(k0, l0, true);
        let rc = st.render_clips();
        let rect = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(900.0, 520.0));
        let t = 0.4;
        let cam = crate::vfx_render::VfxCam::DEFAULT;
        let boxes = crate::vfx_render::vfx_clip_boxes(rect, &rc, t, cam);
        assert!(
            boxes.iter().any(|(i, _)| *i == hidden_i),
            "分层外框必须包含已隐藏层，才能重新点亮它"
        );
        // 扫视口：分层点选（pick_layer_any）能命中隐藏层；普通 pick 永远跳过隐藏层。
        // 取原来最上层的片段来藏：它露出来的区域最多，藏了以后普通点选（只剩下层）与分层点选（仍含它）可对比。
        let mut found_hidden = false;
        let mut y = rect.top() + 8.0;
        while y < rect.bottom() - 8.0 && !found_hidden {
            let mut x = rect.left() + 8.0;
            while x < rect.right() - 8.0 {
                let ptr = egui::pos2(x, y);
                if let Some((i, _)) = crate::vfx_render::vfx_pick_layer_any(rect, &rc, t, ptr, cam) {
                    if i == hidden_i {
                        found_hidden = true;
                        break;
                    }
                }
                if let Some((i, _)) =
                    crate::vfx_render::vfx_pick_clip(rect, &rc, t, ptr, None, cam)
                {
                    assert_ne!(i, hidden_i, "普通视口点选不该命中已隐藏层");
                }
                x += 7.0;
            }
            y += 7.0;
        }
        assert!(found_hidden, "分层点选应该能点中隐藏层");
    }

    #[test]
    fn isolated_layer_can_be_selected_and_cut_at_playhead() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        let (k, l) = (st.clips[1].kind, st.clips[1].layer);
        st.select_only(1);
        st.isolate_layer_only(k, l);
        st.time = st.clips[1].start + st.clips[1].dur * 0.5;
        let before = st.clips.len();
        let msg = st.split_selected().expect("孤立选中的层应能在播放头切开");
        assert_eq!(st.clips.len(), before + 1);
        assert!(msg.contains("切开") || msg.contains("分割"), "{msg}");
        assert_eq!(st.selected_clip, Some(before), "切开后选中右半段，继续按 S 可继续切");
    }

    #[test]
    fn s57_layer_shapes_cover_flat_ring_and_vertical_layers() {
        // 第 57 轮：悬停高亮用「层本体轮廓」（扁平层椭圆 / 光环圆环、竖向层柱体），不再用 8 个大矩形框
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        let hidden_i = st.clips.len() - 1;
        let (k, l) = (st.clips[hidden_i].kind, st.clips[hidden_i].layer);
        st.set_layer_hidden(k, l, true);
        let rc = st.render_clips();
        let rect = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(900.0, 520.0));
        let t = 0.4;
        let shapes =
            crate::vfx_render::vfx_clip_shapes(rect, &rc, t, crate::vfx_render::VfxCam::DEFAULT);
        assert_eq!(shapes.len(), st.clips.len(), "8 层轮廓都在（含已隐藏层）");
        assert!(shapes.iter().any(|(i, _)| *i == hidden_i), "隐藏层也保留轮廓便于重新点亮");
        assert!(shapes.iter().any(|(_, s)| s.flat), "火焰有地面光晕 / 地面火环等扁平层");
        assert!(shapes.iter().any(|(_, s)| !s.flat && !s.external), "火焰有烟柱 / 火团等竖向层");
        assert!(shapes.iter().all(|(_, s)| s.rx > 0.0 && s.ry > 0.0 && s.rect.is_positive()), "轮廓尺寸必须有效");
        // 地面火环按名字识别成「光环圆环」高亮，投影到屏幕上应是横向椭圆
        let ring = st
            .clips
            .iter()
            .enumerate()
            .find(|(_, c)| c.layer_name(false).contains('环'))
            .map(|(i, _)| i)
            .expect("火焰应有地面火环层");
        let (_, s) = shapes.iter().find(|(i, _)| *i == ring).unwrap();
        assert!(s.flat && s.rx >= s.ry, "地面火环应是扁平椭圆 rx={} ry={}", s.rx, s.ry);
    }

    #[test]
    fn s57_layer_dock_wraps_chips_without_overlap() {
        // 第 57 轮：底部层名条 8 个层名能排成一行；窗口变窄时自动折行，不重叠、不出边界
        let widths = [56.0f32; 8];
        let (rects, max_row, h) = wrap_layer_chip_rects(&widths, 10.0, 20.0, 860.0, 24.0, 4.0, 4.0);
        assert_eq!(rects.len(), 8);
        assert!(h <= 24.01, "8 个层名在 835 宽视口应能一行放下：h={h}");
        assert_eq!(rects[0].left(), 10.0);
        assert_eq!(rects[7].right(), 10.0 + 8.0 * 56.0 + 7.0 * 4.0);
        assert!((max_row - (8.0 * 56.0 + 7.0 * 4.0)).abs() < 0.01);
        // 窄窗口：限宽 280 → 4 个一行（232）、共两行（5 个要 296 超宽）
        let (rects, max_row, h) = wrap_layer_chip_rects(&widths, 0.0, 0.0, 280.0, 24.0, 4.0, 4.0);
        assert!((h - 52.0).abs() < 0.01, "两行 24 + 间距 4 → 52，实际 {h}");
        assert!(max_row <= 280.0 + 0.01);
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                assert!(
                    !rects[i].intersects(rects[j]),
                    "层名块不能重叠：{:?} vs {:?}",
                    rects[i],
                    rects[j]
                );
            }
        }
        assert!(rects[4].top() > rects[0].top(), "第 5 个应折到第二行");
        assert_eq!(rects[4].left(), rects[0].left(), "折行后左边对齐");
    }

    // ── 第 32 轮：层叠顺序 · 复制粘贴 · 键盘微移 · 阵列时间错开 ──

    #[test]
    fn reorder_selected_moves_layers_and_keeps_group_order() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        let n = st.clips.len();
        assert_eq!(n, 8, "火焰默认 8 层");
        let nm: Vec<&'static str> = st.clips.iter().map(|c| c.layer_name(false)).collect();
        // 没选中：中文提示、不记撤销
        let err = st.reorder_selected(LayerOrder::Up).unwrap_err();
        assert!(err.contains("点选"), "{err}");
        assert_eq!(st.undo_len(), 0);
        // 单选「体积火团」上移一层：和后面的「白热内核」换位
        let a = nm[2];
        assert_eq!(a, "体积火团");
        st.select_only(2);
        let msg = st.reorder_selected(LayerOrder::Up).unwrap();
        assert!(msg.contains("上移一层") && msg.contains(a) && msg.contains("4 / 8"), "{msg}");
        assert_eq!(st.clips[2].layer_name(false), nm[3]);
        assert_eq!(st.clips[3].layer_name(false), a);
        assert_eq!(st.selected_clip, Some(3), "选中跟着片段走");
        assert_eq!(st.selected_list(), vec![3]);
        let lab = format!("上移一层「{a}」");
        assert_eq!(st.undo_label(), Some(lab.as_str()));
        // 下移一层 → 回原位
        st.reorder_selected(LayerOrder::Down).unwrap();
        assert_eq!(st.clips[2].layer_name(false), a);
        assert_eq!(st.clips[3].layer_name(false), nm[3]);
        assert_eq!(st.selected_clip, Some(2));
        // 置底 → 第 1 层，再下移报错且不记撤销
        let msg = st.reorder_selected(LayerOrder::Bottom).unwrap();
        assert!(msg.contains("置底") && msg.contains("1 / 8"), "{msg}");
        assert_eq!(st.selected_clip, Some(0));
        assert_eq!(st.clips[0].layer_name(false), a);
        let u0 = st.undo_len();
        let err = st.reorder_selected(LayerOrder::Down).unwrap_err();
        assert!(err.contains("最下层"), "{err}");
        assert!(st.reorder_selected(LayerOrder::Bottom).is_err());
        assert_eq!(st.undo_len(), u0, "挪不动不记撤销");
        // 置顶 → 第 8 层（渲染最靠上），再上移报错
        let msg = st.reorder_selected(LayerOrder::Top).unwrap();
        assert!(msg.contains("置顶") && msg.contains("8 / 8") && msg.contains("最靠上"), "{msg}");
        assert_eq!(st.selected_clip, Some(7));
        assert_eq!(st.clips[7].layer_name(false), a);
        let err = st.reorder_selected(LayerOrder::Up).unwrap_err();
        assert!(err.contains("最上层"), "{err}");
        // 撤销一路回到最初顺序
        while st.undo_len() > 0 {
            st.undo();
        }
        let now: Vec<&'static str> = st.clips.iter().map(|c| c.layer_name(false)).collect();
        assert_eq!(now, nm, "撤销恢复原始层序");

        // 多选整组：选中的两段保持相对顺序整体上移 / 下移 / 置顶 / 置底
        let mut m = VfxState::new();
        m.split_all_layers_for_test();
        let nm: Vec<&'static str> = m.clips.iter().map(|c| c.layer_name(false)).collect();
        m.select_many(vec![1, 2], Some(2));
        let msg = m.reorder_selected(LayerOrder::Up).unwrap();
        assert!(msg.contains("2 个片段"), "{msg}");
        let now: Vec<&'static str> = m.clips.iter().map(|c| c.layer_name(false)).collect();
        assert_eq!(now[1], nm[3], "原来在 3 的让位到 1");
        assert_eq!(now[2], nm[1], "选中的第一段挪到 2");
        assert_eq!(now[3], nm[2], "选中的第二段挪到 3（相对顺序不变）");
        assert_eq!(m.selected_list(), vec![2, 3]);
        assert_eq!(m.selected_clip, Some(3), "主选中跟着原主选中走");
        // 下移回来
        m.reorder_selected(LayerOrder::Down).unwrap();
        let now: Vec<&'static str> = m.clips.iter().map(|c| c.layer_name(false)).collect();
        assert_eq!(now, nm);
        assert_eq!(m.selected_list(), vec![1, 2]);
        // 置顶 → 最后两格
        m.reorder_selected(LayerOrder::Top).unwrap();
        let now: Vec<&'static str> = m.clips.iter().map(|c| c.layer_name(false)).collect();
        let mut expect: Vec<&str> = vec![nm[0]];
        expect.extend_from_slice(&nm[3..]);
        expect.extend_from_slice(&[nm[1], nm[2]]);
        assert_eq!(now, expect);
        assert_eq!(m.selected_list(), vec![6, 7]);
        // 置底 → 最前两格
        m.reorder_selected(LayerOrder::Bottom).unwrap();
        let now: Vec<&'static str> = m.clips.iter().map(|c| c.layer_name(false)).collect();
        let mut expect: Vec<&str> = vec![nm[1], nm[2], nm[0]];
        expect.extend_from_slice(&nm[3..]);
        assert_eq!(now, expect);
        assert_eq!(m.selected_list(), vec![0, 1]);
        // 整组已到底：再下移 / 再置底都报错，不记撤销
        let u1 = m.undo_len();
        assert!(m.reorder_selected(LayerOrder::Down).unwrap_err().contains("2 个片段"));
        assert!(m.reorder_selected(LayerOrder::Bottom).is_err());
        assert_eq!(m.undo_len(), u1);
    }

    #[test]
    fn copy_and_paste_keeps_relative_time_and_selects_pasted_group() {
        let mut st = VfxState::new();
        // 空剪贴板粘贴 / 没选中复制 → 中文提示
        assert!(st.paste_clipboard().unwrap_err().contains("Ctrl+C"));
        assert!(st.copy_selected().unwrap_err().contains("选中"));
        // 造两段相对时间：0.20 s 与 0.50 s
        st.clear_timeline();
        let a = st.add_component(0, 0, 0.20);
        st.clips[a].start = 0.20;
        st.clips[a].dur = 0.60;
        let b = st.add_component(0, 1, 0.50);
        st.clips[b].start = 0.50;
        st.clips[b].dur = 0.80;
        st.select_many(vec![a, b], Some(a));
        let msg = st.copy_selected().unwrap();
        assert!(msg.contains("2 个片段") && msg.contains("Ctrl+V"), "{msg}");
        let undo_before = st.undo_len();
        // 播放头 1.00 s 粘贴：最早那段对齐 1.00，另一段保持 +0.30 的相对时间
        st.time = 1.00;
        let msg = st.paste_clipboard().unwrap();
        assert!(msg.contains("2 个片段") && msg.contains("1.00"), "{msg}");
        assert_eq!(st.clips.len(), 4);
        assert!((st.clips[2].start - 1.00).abs() < 1e-4, "{}", st.clips[2].start);
        assert!((st.clips[3].start - 1.30).abs() < 1e-4, "{}", st.clips[3].start);
        assert_eq!(st.clips[2].layer, st.clips[0].layer);
        assert_eq!(st.clips[3].layer, st.clips[1].layer);
        assert_eq!(st.clips[2].dur, 0.60);
        assert_eq!(st.clips[3].dur, 0.80);
        assert_eq!(st.selected_list(), vec![2, 3]);
        assert_eq!(st.selected_clip, Some(3));
        assert_eq!(st.undo_len(), undo_before + 1, "粘贴一步撤销");
        assert!(st.undo_label().unwrap().contains("粘贴 2 个片段"));
        // 撤销 → 副本消失；剪贴板还在，可以再粘
        st.undo();
        assert_eq!(st.clips.len(), 2);
        st.time = 0.10;
        st.paste_clipboard().unwrap();
        assert!((st.clips[2].start - 0.10).abs() < 1e-4, "{}", st.clips[2].start);
        assert!((st.clips[3].start - 0.40).abs() < 1e-4, "{}", st.clips[3].start);
        // 播放头在 0 s 粘贴：相对时间仍是正的
        st.undo();
        st.time = 0.0;
        st.paste_clipboard().unwrap();
        assert!(st.clips[2].start.abs() < 1e-4 && (st.clips[3].start - 0.30).abs() < 1e-4);
        // 单选复制 / 粘贴到播放头
        st.select_only(0);
        st.copy_selected().unwrap();
        st.time = 0.44;
        let msg = st.paste_clipboard().unwrap();
        assert!(msg.contains("已粘贴") && msg.contains("0.44"), "{msg}");
        let last = st.clips.len() - 1;
        assert!((st.clips[last].start - 0.44).abs() < 1e-4, "{}", st.clips[last].start);
        assert_eq!(st.clips[last].dur, 0.60);
        assert_eq!(st.selected_clip, Some(last));
        assert_eq!(st.selected_list(), vec![last]);
    }

    #[test]
    fn nudge_selected_steps_clamps_at_zero_and_merges_undo() {
        let mut st = VfxState::new();
        assert!(st.nudge_selected(1, 0.05).unwrap_err().contains("微移"));
        st.clear_timeline();
        let a = st.add_component(0, 0, 0.0);
        st.clips[a].start = 0.10;
        let b = st.add_component(1, 0, 0.0);
        st.clips[b].start = 0.30;
        st.select_many(vec![a, b], Some(a));
        let u_before = st.undo_len();
        // → 0.05：整组右移，相对时间差保持 0.20
        let msg = st.nudge_selected(1, 0.05).unwrap();
        assert!(msg.contains("右移 0.05") && msg.contains("0.15"), "{msg}");
        assert!((st.clips[a].start - 0.15).abs() < 1e-4, "{}", st.clips[a].start);
        assert!((st.clips[b].start - 0.35).abs() < 1e-4, "{}", st.clips[b].start);
        assert_eq!(st.undo_len(), u_before + 1);
        // ← 0.25（Ctrl 大步）：最早那段被 0 s 夹住，整组只能走 -0.15，相对时间差不变
        let msg = st.nudge_selected(-1, 0.25).unwrap();
        assert!(msg.contains("左移 0.15"), "{msg}");
        assert!(st.clips[a].start.abs() < 1e-4);
        assert!((st.clips[b].start - 0.20).abs() < 1e-4);
        // 已经贴 0：再往左报错，不记撤销
        assert!(st.nudge_selected(-1, 0.05).unwrap_err().contains("0.00"));
        assert_eq!(st.undo_len(), u_before + 1);
        // 700 ms 内连续微移合并成一步撤销
        for _ in 0..3 {
            st.nudge_selected(1, 0.05).unwrap();
        }
        assert!((st.clips[a].start - 0.15).abs() < 1e-4, "{}", st.clips[a].start);
        assert!((st.clips[b].start - 0.35).abs() < 1e-4, "{}", st.clips[b].start);
        assert_eq!(st.undo_len(), u_before + 1, "连续微移合并成一步");
        let u = st.undo();
        assert!(u.contains("微移"), "{u}");
        assert!((st.clips[a].start - 0.10).abs() < 1e-4, "一步撤回全部连续微移");
        assert!((st.clips[b].start - 0.30).abs() < 1e-4);
        // 单选微移：提示带片段名
        st.select_only(b);
        let msg = st.nudge_selected(-1, 0.05).unwrap();
        assert!(msg.contains("左移 0.05") && msg.contains("起点 0.25"), "{msg}");
    }

    #[test]
    fn duplicate_array_stagger_offsets_start_times_and_undoes_once() {
        let mut st = VfxState::new();
        st.clear_timeline();
        let i = st.add_component(0, 0, 0.0);
        st.clips[i].start = 0.20;
        st.clips[i].dur = 0.50;
        st.select_only(i);
        let msg = st.duplicate_array(3, ArrayLayout::Row, 0.15).unwrap();
        assert!(msg.contains("每份延后 0.15 s"), "{msg}");
        assert_eq!(st.clips.len(), 4);
        let starts: Vec<f32> = st.clips[1..].iter().map(|c| c.start).collect();
        assert!((starts[0] - 0.35).abs() < 1e-4, "{starts:?}");
        assert!((starts[1] - 0.50).abs() < 1e-4, "{starts:?}");
        assert!((starts[2] - 0.65).abs() < 1e-4, "{starts:?}");
        assert!((st.clips[0].start - 0.20).abs() < 1e-4, "原片段不动");
        assert!(st.clips[1..].iter().all(|c| c.dur == 0.50));
        // 空间排布仍然是往右等间距
        assert!(st.clips[1].params.ox > 0.0 && st.clips[2].params.ox > st.clips[1].params.ox);
        // 一步撤销：3 个副本一起回去
        let u = st.undo();
        assert!(u.contains("3 份"), "{u}");
        assert_eq!(st.clips.len(), 1);
        // 错开 = 0 → 副本与原片段同一起点、提示不带延后字样
        let msg = st.duplicate_array(2, ArrayLayout::Column, 0.0).unwrap();
        assert!(!msg.contains("延后"), "{msg}");
        assert!(st.clips[1..].iter().all(|c| (c.start - 0.20).abs() < 1e-5));
        // 离谱的错开值：负值当 0，99 夹回 2 s/份
        st.undo();
        let msg = st.duplicate_array(1, ArrayLayout::Row, -3.0).unwrap();
        assert!(!msg.contains("延后"), "{msg}");
        assert!((st.clips[1].start - 0.20).abs() < 1e-5);
        st.undo();
        let msg = st.duplicate_array(1, ArrayLayout::Row, 99.0).unwrap();
        assert!(msg.contains("每份延后 2.00 s"), "{msg}");
        assert!((st.clips[1].start - 2.20).abs() < 1e-4, "{}", st.clips[1].start);
    }

    // ── 第 38 轮：淡入淡出曲线 + 自动交叉淡化 ──

    #[test]
    fn fade_curve_and_auto_crossfade_persist_undo_and_weights() {
        // 四条淡入淡出曲线端点 / 中点
        for cv in 0u8..=3 {
            assert!((paint::fade_curve_progress(cv, 0.0) - 0.0).abs() < 1e-6);
            assert!((paint::fade_curve_progress(cv, 1.0) - 1.0).abs() < 1e-6);
        }
        assert!((paint::fade_curve_progress(0, 0.5) - 0.5).abs() < 1e-6);
        assert!((paint::fade_curve_progress(1, 0.5) - 0.5).abs() < 1e-6);
        assert!((paint::fade_curve_progress(2, 0.5) - 0.25).abs() < 1e-6);
        assert!((paint::fade_curve_progress(3, 0.5) - 0.75).abs() < 1e-6);
        // 非法曲线号按平滑处理；输入 0–1 之外夹紧
        assert!((paint::fade_curve_progress(9, 0.25) - paint::fade_curve_progress(0, 0.25)).abs() < 1e-6);
        assert!(paint::fade_curve_progress(1, -2.0).abs() < 1e-6);
        assert!((paint::fade_curve_progress(1, 9.0) - 1.0).abs() < 1e-6);
        // 权重：dur 2.0 / 淡入 1.0 / 淡出 1.0，local 0.5 → 线性 0.5、缓起 0.25、缓落 0.75；平滑默认与老公式一致
        assert!((paint::clip_fade_weight_c(2.0, 0.5, 1.0, 1.0, 1) - 0.5).abs() < 1e-6);
        assert!((paint::clip_fade_weight_c(2.0, 0.5, 1.0, 1.0, 2) - 0.25).abs() < 1e-6);
        assert!((paint::clip_fade_weight_c(2.0, 0.5, 1.0, 1.0, 3) - 0.75).abs() < 1e-6);
        assert!(
            (paint::clip_fade_weight_c(2.0, 0.25, 1.0, 1.0, 0) - 0.15625).abs()
                < 1e-6
        );
        // 淡出是同一曲线对「剩余比例」取权重（镜像）：local 1.5（剩一半）→ 线性 0.5、缓起 0.25（前段掉得快、尾巴慢）、缓落 0.75（前段稳、末尾收得快）
        assert!((paint::clip_fade_weight_c(2.0, 1.5, 1.0, 1.0, 1) - 0.5).abs() < 1e-6);
        assert!((paint::clip_fade_weight_c(2.0, 1.5, 1.0, 1.0, 2) - 0.25).abs() < 1e-6);
        assert!((paint::clip_fade_weight_c(2.0, 1.5, 1.0, 1.0, 3) - 0.75).abs() < 1e-6);
        // 中段（既不在淡入也不在淡出）恒 1
        assert!((paint::clip_fade_weight_c(3.0, 1.5, 0.5, 0.5, 2) - 1.0).abs() < 1e-6);

        let sep = |st: &mut VfxState| {
            st.last_param_undo =
                Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        };
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        assert_eq!(st.xfade_secs, 0.30);
        assert!(st.clips.iter().all(|c| c.fade_curve == 0));
        // 单选设置曲线 → 撤销名 + 文案 + 权重走新曲线
        st.select_only(2);
        let _ = st.set_clip_fade(2, 0.45, 0.35);
        assert!((st.clips[2].fade_gain(0.18) - paint::clip_fade_weight_c(1.2, 0.18, 0.45, 0.35, 0)).abs() < 1e-6);
        sep(&mut st);
        let msg = st.set_selected_fade_curve(2).unwrap();
        assert!(msg.contains("淡入淡出曲线：缓起"), "{msg}");
        assert_eq!(st.clips[2].fade_curve, 2);
        assert_eq!(st.undo_label(), Some("调淡入淡出曲线"));
        assert!((st.clips[2].fade_gain(0.18) - (0.18f32 / 0.45).powi(2)).abs() < 1e-5);
        // 无变化：不记新撤销，仍返回文案
        let depth = st.undo_stack.len();
        let same = st.set_selected_fade_curve(2).unwrap();
        assert!(same.contains("缓起"), "{same}");
        assert_eq!(st.undo_stack.len(), depth);
        // 多选整组改曲线（隔开 700 ms 合并窗口，单独一步撤销）
        st.select_many(vec![1usize, 2, 3], Some(2));
        sep(&mut st);
        let m2 = st.set_selected_fade_curve(3).unwrap();
        assert!(m2.contains("3 个片段淡入淡出曲线设为 缓落"), "{m2}");
        assert!(st.clips[1..=3].iter().all(|c| c.fade_curve == 3));
        assert_eq!(st.undo_label(), Some("批量调淡入淡出曲线"));
        // 撤销：先回「批量调淡入淡出曲线」前的状态（片段 2 还是缓起），再撤单选的「调淡入淡出曲线」→ 回平滑
        let u = st.undo();
        assert!(u.contains("批量调淡入淡出曲线"), "{u}");
        assert_eq!(st.clips[2].fade_curve, 2);
        assert_eq!(st.clips[1].fade_curve, 0);
        let u2 = st.undo();
        assert!(u2.contains("调淡入淡出曲线"), "{u2}");
        assert_eq!(st.clips[2].fade_curve, 0);

        // 落盘 → 读回：fade_curve 原样回来
        st.clips[2].fade_curve = 3;
        let docs = st.clip_docs();
        assert_eq!(docs[2].fade_curve, 3);
        let mut back = VfxState::new();
        back.clips_from_docs(&docs);
        assert_eq!(back.clips[2].fade_curve, 3);
        assert_eq!(back.clips[0].fade_curve, 0);
        let rc = st.render_clips();
        assert_eq!(rc[2].fade_curve, 3);
        // 非法值夹紧
        let mut dirty = st.clip_docs();
        dirty[2].fade_curve = 99;
        let mut b2 = VfxState::new();
        b2.clips_from_docs(&dirty);
        assert_eq!(b2.clips[2].fade_curve, 3);

        // 自动交叉淡化：默认全部 start=0 → 报错提示
        let mut xf = VfxState::new();
        xf.split_all_layers_for_test();
        xf.select_only(2);
        let err = xf.auto_crossfade_selected(0.30).unwrap_err();
        assert!(err.contains("后面没有起点更晚的片段"), "{err}");
        // 把「白热内核」放到 1.20 → 选「体积火团」自动交叉淡化 0.30 → 白热内核前移到 0.90
        xf.clips[3].start = 1.2;
        let m = xf.auto_crossfade_selected(0.30).unwrap();
        assert!(m.contains("已建立交叉淡化"), "{m}");
        assert!(m.contains("重叠 0.30 s"), "{m}");
        assert!((xf.clips[3].start - 0.90).abs() < 1e-5, "start={}", xf.clips[3].start);
        assert!((xf.clips[2].fade_out - 0.30).abs() < 1e-5);
        assert!((xf.clips[3].fade_in - 0.30).abs() < 1e-5);
        assert_eq!(xf.undo_label(), Some("自动交叉淡化"));
        // 重叠区里两段权重互补：local 1.05（重叠中点）各 50%
        let wa = xf.clips[2].fade_gain(1.05);
        let wb = xf.clips[3].fade_gain(1.05 - 0.90);
        assert!((wa - 0.5).abs() < 1e-5, "wa={wa}");
        assert!((wb - 0.5).abs() < 1e-5, "wb={wb}");
        // 线性曲线下整段重叠区权重和恒 1
        xf.set_selected_fade_curve(1).unwrap();
        xf.select_only(3);
        xf.set_selected_fade_curve(1).unwrap();
        for k in 0..=10 {
            let l = k as f32 / 10.0;
            let t = 0.90 + l * 0.30;
            let s = xf.clips[2].fade_gain(t) + xf.clips[3].fade_gain(t - 0.90);
            assert!((s - 1.0).abs() < 1e-4, "t={t} sum={s}");
        }
        // 再按一次：已经重叠 → 不记撤销
        xf.select_only(2);
        // 先把刚才改曲线的撤销步（调淡入淡出曲线）弹掉，回到交叉淡化那一步
        let mut guard = 0;
        while xf.undo_label().as_deref() == Some("调淡入淡出曲线") && guard < 4 {
            let _ = xf.undo();
            guard += 1;
        }
        assert_eq!(xf.undo_label(), Some("自动交叉淡化"));
        let d = xf.undo_stack.len();
        let again = xf.auto_crossfade_selected(0.30).unwrap();
        assert!(again.contains("已经是交叉淡化状态"), "{again}");
        assert_eq!(xf.undo_stack.len(), d);
        // 撤销回到白热内核 1.20、无淡入淡出
        let u = xf.undo();
        assert!(u.contains("自动交叉淡化"), "{u}");
        assert!((xf.clips[3].start - 1.2).abs() < 1e-5);
        assert!(xf.clips[2].fade_out == 0.0 && xf.clips[3].fade_in == 0.0);
        // 过渡时长夹到两段时长以内：给 5.0 s → 实际重叠 = min(dur) = 1.2 → 白热内核起点 0.0
        xf.select_only(2);
        let m = xf.auto_crossfade_selected(5.0).unwrap();
        assert!(m.contains("重叠 1.20 s"), "{m}");
        assert!(xf.clips[3].start.abs() < 1e-5);
        assert!((xf.clips[2].fade_out - 1.2).abs() < 1e-5 || (xf.clips[2].fade_out + xf.clips[2].fade_in - 1.2).abs() < 1e-4);
        // 多选：起点相同的片段（默认全 0）→ 报错
        let mut ms = VfxState::new();
        ms.split_all_layers_for_test();
        ms.select_many(vec![2usize, 3, 4], Some(3));
        let err = ms.auto_crossfade_selected(0.30).unwrap_err();
        assert!(err.contains("起点相同"), "{err}");
        // 错开后多选：2→3→4 依次建立两处交叉淡化
        ms.clips[3].start = 1.2;
        ms.clips[4].start = 2.4;
        let m = ms.auto_crossfade_selected(0.30).unwrap();
        assert!(m.contains("已在 2 处相邻片段"), "{m}");
        assert_eq!(ms.undo_label(), Some("批量自动交叉淡化"));
        assert!((ms.clips[3].start - 0.90).abs() < 1e-5);
        assert!((ms.clips[4].start - 1.80).abs() < 1e-5, "c4={}", ms.clips[4].start);
        assert!((ms.clips[2].fade_out - 0.30).abs() < 1e-5 && (ms.clips[3].fade_in - 0.30).abs() < 1e-5);
        // 中间段 3 同时带 淡入 0.30（来自 2→3）与 淡出 0.30（来自 3→4）
        assert!((ms.clips[3].fade_out - 0.30).abs() < 1e-5 && (ms.clips[4].fade_in - 0.30).abs() < 1e-5);
    }

    // ── 第 33 轮：片段淡入淡出 ──

    #[test]
    fn set_clip_fade_clamps_merges_undo_and_clears() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        assert!(st.clips.iter().all(|c| c.fade_in == 0.0 && c.fade_out == 0.0), "默认没有淡入淡出");
        st.select_only(2);
        let dur = st.clips[2].dur;
        assert!(dur > 0.6, "默认片段时长 {dur}");
        let u0 = st.undo_len();
        // 正常设置：提示带组件名和两个时长，记一步撤销
        let msg = st.set_clip_fade(2, 0.35, 0.25).unwrap();
        assert!(msg.contains("体积火团") && msg.contains("淡入 0.35 s") && msg.contains("淡出 0.25 s"), "{msg}");
        assert_eq!((st.clips[2].fade_in, st.clips[2].fade_out), (0.35, 0.25));
        assert_eq!(st.undo_len(), u0 + 1);
        assert_eq!(st.undo_label(), Some("调淡入淡出"));
        // 700 ms 内连续调节合并成一步撤销
        st.set_clip_fade(2, 0.40, 0.25).unwrap();
        st.set_clip_fade(2, 0.40, 0.15).unwrap();
        assert_eq!(st.undo_len(), u0 + 1, "连续调节合并成一步");
        assert_eq!((st.clips[2].fade_in, st.clips[2].fade_out), (0.40, 0.15));
        // 一步撤销回到全 0
        let u = st.undo();
        assert!(u.contains("调淡入淡出"), "{u}");
        assert_eq!((st.clips[2].fade_in, st.clips[2].fade_out), (0.0, 0.0));
        // 淡入 + 淡出 超过片段时长 → 按比例缩到正好等于时长
        let _ = st.set_clip_fade(2, 5.0, 5.0).unwrap();
        let (fi, fo) = (st.clips[2].fade_in, st.clips[2].fade_out);
        assert!((fi + fo - dur).abs() < 1e-3, "fi={fi} fo={fo} dur={dur}");
        assert!((fi - fo).abs() < 1e-4);
        // 负数当 0
        let msg = st.set_clip_fade(2, -1.0, -1.0).unwrap();
        assert!(msg.contains("无淡入淡出"), "{msg}");
        assert_eq!((st.clips[2].fade_in, st.clips[2].fade_out), (0.0, 0.0));
        // 不存在的片段 → 报错
        assert!(st.set_clip_fade(99, 0.1, 0.1).unwrap_err().contains("不存在"));
        // 清除：有淡入淡出才记撤销，清除后归零
        st.set_clip_fade(2, 0.30, 0.20).unwrap();
        let u1 = st.undo_len();
        let msg = st.clear_selected_fades().unwrap();
        assert!(msg.contains("清除") && msg.contains("体积火团"), "{msg}");
        assert_eq!((st.clips[2].fade_in, st.clips[2].fade_out), (0.0, 0.0));
        assert_eq!(st.undo_len(), u1 + 1);
        assert_eq!(st.undo_label(), Some("清除淡入淡出"));
        // 再清除：本来就没有 → 报错且不记撤销
        assert!(st.clear_selected_fades().unwrap_err().contains("没有淡入淡出"));
        assert_eq!(st.undo_len(), u1 + 1);
        // 多选清除：一起归零、一步撤销
        st.set_clip_fade(2, 0.20, 0.10).unwrap();
        st.select_only(3);
        st.set_clip_fade(3, 0.15, 0.15).unwrap();
        st.select_many(vec![2, 3], Some(2));
        let msg = st.clear_selected_fades().unwrap();
        assert!(msg.contains("2 个片段"), "{msg}");
        assert!(st.clips[2].fade_in == 0.0 && st.clips[3].fade_in == 0.0);
    }

    #[test]
    fn clip_fade_weight_curve_default_60ms_and_custom_smoothstep() {
        use crate::vfx_render::clip_fade_weight;
        // 默认淡入淡出 = 0 → 头尾各留 60 ms 硬边打底
        assert_eq!(clip_fade_weight(1.0, 0.0, 0.0, 0.0), 0.0);
        assert!((clip_fade_weight(1.0, 0.03, 0.0, 0.0) - 0.5).abs() < 1e-5);
        assert_eq!(clip_fade_weight(1.0, 0.06, 0.0, 0.0), 1.0);
        assert_eq!(clip_fade_weight(1.0, 0.5, 0.0, 0.0), 1.0);
        assert_eq!(clip_fade_weight(1.0, 0.94, 0.0, 0.0), 1.0);
        assert!((clip_fade_weight(1.0, 0.97, 0.0, 0.0) - 0.5).abs() < 1e-5);
        assert_eq!(clip_fade_weight(1.0, 1.0, 0.0, 0.0), 0.0);
        // 自定义：淡入 0.4 s / 淡出 0.2 s → smoothstep 中点 0.5，走完各自时长回到 1
        assert_eq!(clip_fade_weight(1.2, 0.0, 0.4, 0.2), 0.0);
        assert!((clip_fade_weight(1.2, 0.2, 0.4, 0.2) - 0.5).abs() < 1e-5);
        assert_eq!(clip_fade_weight(1.2, 0.4, 0.4, 0.2), 1.0);
        assert_eq!(clip_fade_weight(1.2, 0.6, 0.4, 0.2), 1.0);
        assert!((clip_fade_weight(1.2, 1.1, 0.4, 0.2) - 0.5).abs() < 1e-5);
        assert_eq!(clip_fade_weight(1.2, 1.0, 0.4, 0.2), 1.0);
        assert_eq!(clip_fade_weight(1.2, 1.2, 0.4, 0.2), 0.0);
        // 全程 0–1 且中间段不衰减
        let mut prev = -1.0;
        for k in 0..=40 {
            let w = clip_fade_weight(1.2, k as f32 * 0.03, 0.4, 0.2);
            assert!((0.0..=1.0).contains(&w), "w={w}");
            if k <= 12 {
                assert!(w >= prev - 1e-6, "淡入段单调不减 k={k} w={w} prev={prev}");
            }
            prev = w;
        }
        // 片段自己算的 fade_gain 和预览渲染共用同一公式
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.select_only(2);
        st.set_clip_fade(2, 0.4, 0.2).unwrap();
        let c = &st.clips[2];
        for local in [0.0f32, 0.1, 0.2, 0.4, 0.7, c.dur - 0.1, c.dur] {
            let a = c.fade_gain(local);
            let b = clip_fade_weight(c.dur, local, 0.4, 0.2);
            assert!((a - b).abs() < 1e-6, "local={local} {a} vs {b}");
        }
    }

    #[test]
    fn fade_persist_render_split_copy_and_clamp() {
        // clamp_fades：边界 / 成比例缩
        assert_eq!(VfxClip::clamp_fades(0.3, 0.2, 1.2), (0.3, 0.2));
        let (fi, fo) = VfxClip::clamp_fades(0.8, 0.8, 1.2);
        assert!((fi - 0.6).abs() < 1e-5 && (fo - 0.6).abs() < 1e-5, "{fi} {fo}");
        assert_eq!(VfxClip::clamp_fades(10.0, 0.0, 1.0), (1.0, 0.0));
        assert_eq!(VfxClip::clamp_fades(-1.0, 0.2, 1.0), (0.0, 0.2));

        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.select_only(2);
        st.set_clip_fade(2, 0.30, 0.20).unwrap();
        // 落盘 → 读回：淡入淡出原样回来
        let docs = st.clip_docs();
        assert_eq!((docs[2].fade_in, docs[2].fade_out), (0.30, 0.20));
        let mut back = VfxState::new();
        back.clips_from_docs(&docs);
        assert_eq!(back.clips.len(), docs.len());
        assert_eq!((back.clips[2].fade_in, back.clips[2].fade_out), (0.30, 0.20));
        assert!(back.clips[0].fade_in == 0.0 && back.clips[0].fade_out == 0.0);
        // 老档 / 脏数据：fade 超长 → 夹进片段时长；负数 → 0
        let mut dirty = docs.clone();
        dirty[2].fade_in = 99.0;
        dirty[2].fade_out = 99.0;
        dirty[3].fade_in = -5.0;
        dirty[3].fade_out = 0.25;
        let mut b2 = VfxState::new();
        b2.clips_from_docs(&dirty);
        let d2 = b2.clips[2].dur;
        assert!((b2.clips[2].fade_in + b2.clips[2].fade_out - d2).abs() < 1e-3);
        assert_eq!((b2.clips[3].fade_in, b2.clips[3].fade_out), (0.0, 0.25));
        // 预览用的 render_clips 带上淡入淡出
        let rc = st.render_clips();
        assert_eq!((rc[2].fade_in, rc[2].fade_out), (0.30, 0.20));
        assert_eq!((rc[0].fade_in, rc[0].fade_out), (0.0, 0.0));

        // 分割：左段保留淡入（夹进左段时长），右段保留淡出；中间切口不凭空长出淡入淡出
        let mut sp = VfxState::new();
        sp.split_all_layers_for_test();
        sp.select_only(2);
        let full = sp.clips[2].dur;
        sp.set_clip_fade(2, 0.30, 0.20).unwrap();
        sp.clips[2].start = 0.0;
        sp.time = full * 0.5;
        let cut_msg = sp.split_selected().unwrap();
        assert!(cut_msg.contains("分割"), "{cut_msg}");
        let left = &sp.clips[2];
        let right = sp.clips.last().unwrap();
        assert_eq!(left.fade_out, 0.0, "左段不收尾");
        assert!((left.fade_in - 0.30f32.min(left.dur)).abs() < 1e-5, "left={} dur={}", left.fade_in, left.dur);
        assert_eq!(right.fade_in, 0.0, "右段不从中间淡入");
        assert_eq!(right.fade_out, 0.20);
        // 复制 / 粘贴 / 阵列：淡入淡出跟着副本走
        let mut cp = VfxState::new();
        cp.split_all_layers_for_test();
        cp.select_only(2);
        cp.set_clip_fade(2, 0.25, 0.15).unwrap();
        cp.duplicate_selected().unwrap();
        let last = cp.clips.len() - 1;
        assert_eq!((cp.clips[last].fade_in, cp.clips[last].fade_out), (0.25, 0.15));
        cp.select_only(2);
        cp.copy_selected().unwrap();
        cp.time = 0.5;
        cp.paste_clipboard().unwrap();
        let pasted = cp.clips.last().unwrap();
        assert_eq!((pasted.fade_in, pasted.fade_out), (0.25, 0.15));
        cp.select_only(2);
        cp.duplicate_array(2, ArrayLayout::Row, 0.0).unwrap();
        assert!(cp.clips[cp.clips.len() - 2..]
            .iter()
            .all(|c| c.fade_in == 0.25 && c.fade_out == 0.15));
    }

    // ── 第 34 轮：片段播放速度 ──

    #[test]
    fn set_clip_speed_clamps_merges_undo_and_resets() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        assert!(st.clips.iter().all(|c| c.speed == 1.0), "默认全部原速");
        st.select_only(2);
        let u0 = st.undo_len();
        let (s0, d0) = (st.clips[2].start, st.clips[2].dur);
        // 正常设置：提示带组件名、速度倍率和「时间线时长不变」，记一步撤销
        let msg = st.set_clip_speed(2, 2.0).unwrap();
        assert!(msg.contains("体积火团") && msg.contains("2.00×") && msg.contains("时间线时长不变"), "{msg}");
        assert_eq!(st.clips[2].speed, 2.0);
        assert_eq!(st.undo_len(), u0 + 1);
        assert_eq!(st.undo_label(), Some("调片段速度"));
        // 时间线位置 / 时长不动
        assert_eq!((st.clips[2].start, st.clips[2].dur), (s0, d0));
        // 700 ms 内连续调节合并成一步撤销
        st.set_clip_speed(2, 2.5).unwrap();
        st.set_clip_speed(2, 3.0).unwrap();
        assert_eq!(st.undo_len(), u0 + 1, "连续调节合并成一步");
        assert_eq!(st.clips[2].speed, 3.0);
        // 一步撤销回到 1.0
        let u = st.undo();
        assert!(u.contains("调片段速度"), "{u}");
        assert_eq!(st.clips[2].speed, 1.0);
        // 按 0.01 取整
        let _ = st.set_clip_speed(2, 1.234).unwrap();
        assert_eq!(st.clips[2].speed, 1.23);
        // 夹到 0.10–8.00；非有限值按原速
        let _ = st.set_clip_speed(2, 99.0).unwrap();
        assert_eq!(st.clips[2].speed, 8.0);
        let _ = st.set_clip_speed(2, -5.0).unwrap();
        assert_eq!(st.clips[2].speed, 0.1);
        let _ = st.set_clip_speed(2, 0.0).unwrap();
        assert_eq!(st.clips[2].speed, 0.1);
        let _ = st.set_clip_speed(2, f32::NAN).unwrap();
        assert_eq!(st.clips[2].speed, 1.0);
        let msg = st.set_clip_speed(2, f32::INFINITY).unwrap();
        assert!(msg.contains("1.00×") && msg.contains("原速"), "{msg}");
        assert_eq!(st.clips[2].speed, 1.0);
        // 1× 的提示带「原速」
        let msg = st.set_clip_speed(2, 1.0).unwrap();
        assert!(msg.contains("原速"), "{msg}");
        // 不存在的片段 → 报错
        assert!(st.set_clip_speed(99, 2.0).unwrap_err().contains("不存在"));

        // 重置：多选一起归 1×，一步撤销
        let _ = st.set_clip_speed(2, 2.0).unwrap();
        st.select_only(3);
        let _ = st.set_clip_speed(3, 0.5).unwrap();
        st.select_many(vec![2, 3], Some(2));
        let msg = st.reset_selected_speeds().unwrap();
        assert!(msg.contains("2 个片段") && msg.contains("1.00×"), "{msg}");
        assert_eq!((st.clips[2].speed, st.clips[3].speed), (1.0, 1.0));
        assert_eq!(st.undo_label(), Some("重置片段速度"));
        let u = st.undo();
        assert!(u.contains("重置片段速度"), "{u}");
        assert_eq!((st.clips[2].speed, st.clips[3].speed), (2.0, 0.5));
        // 本来全是原速 → 报错
        st.select_only(0);
        assert!(st.reset_selected_speeds().unwrap_err().contains("本来都是原速"));
        // 单选重置：提示带名字
        st.select_only(2);
        let msg = st.reset_selected_speeds().unwrap();
        assert!(msg.contains("体积火团") && msg.contains("1.00×"), "{msg}");
        assert_eq!(st.clips[2].speed, 1.0);
        // 没选片段 → 报错
        st.clear_selection();
        assert!(st.reset_selected_speeds().unwrap_err().contains("先在时间线上点选"));
    }

    #[test]
    fn speed_curve_persist_render_split_copy_and_clamp() {
        use crate::vfx_render::clip_effect_time;
        // clamp_speed：边界 / 非有限值
        assert_eq!(VfxClip::clamp_speed(1.0), 1.0);
        assert_eq!(VfxClip::clamp_speed(0.0), 0.1);
        assert_eq!(VfxClip::clamp_speed(-3.0), 0.1);
        assert_eq!(VfxClip::clamp_speed(99.0), 8.0);
        assert_eq!(VfxClip::clamp_speed(f32::NAN), 1.0);
        assert_eq!(VfxClip::clamp_speed(f32::INFINITY), 1.0);

        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.select_only(2);
        st.set_clip_speed(2, 2.0).unwrap();
        let c = &st.clips[2];
        // effect_time_at：offset + local × 速度
        let c2 = c.clone();
        for local in [0.0f32, 0.15, 0.3, 0.6, c2.dur] {
            let want = c2.offset + local * 2.0;
            assert!((c2.effect_time_at(local) - want).abs() < 1e-5, "local={local}");
        }
        assert!((c2.effect_time_at(c2.dur) - c2.offset - c2.dur * 2.0).abs() < 1e-4);

        // 落盘 → 读回：速度原样回来
        let docs = st.clip_docs();
        assert_eq!(docs[2].speed, 2.0);
        assert!(docs[0].speed == 1.0 && docs[1].speed == 1.0);
        let mut back = VfxState::new();
        back.clips_from_docs(&docs);
        assert_eq!(back.clips.len(), docs.len());
        assert_eq!(back.clips[2].speed, 2.0);
        assert!(back.clips[0].speed == 1.0);
        // 脏数据：0 → 0.1；超大 → 8.0；NaN → 1.0
        let mut dirty = docs.clone();
        dirty[2].speed = 0.0;
        dirty[3].speed = 100.0;
        dirty[0].speed = f32::NAN;
        let mut b2 = VfxState::new();
        b2.clips_from_docs(&dirty);
        assert_eq!(b2.clips[2].speed, 0.1);
        assert_eq!(b2.clips[3].speed, 8.0);
        assert_eq!(b2.clips[0].speed, 1.0);

        // 预览用的 render_clips 带上速度，并和片段自己的 effect_time_at 用同一公式
        let rc = st.render_clips();
        assert_eq!(rc[2].speed, 2.0);
        assert_eq!(rc[0].speed, 1.0);
        for local in [0.0f32, 0.2, 0.6, 1.2] {
            let a = st.clips[2].effect_time_at(local);
            let b = clip_effect_time(&rc[2], local);
            assert!((a - b).abs() < 1e-5, "local={local} {a} vs {b}");
        }
        // RenderClip 里的非法速度按原速，不炸成 NaN
        let mut bad = rc[2].clone();
        bad.speed = f32::NAN;
        assert!((clip_effect_time(&bad, 0.5) - (bad.offset + 0.5)).abs() < 1e-5);
        bad.speed = -2.0;
        assert!((clip_effect_time(&bad, 0.5) - bad.offset).abs() < 1e-5);
        // 淡入淡出权重仍按未乘速度的片段本地时间算（不受速度影响）
        st.set_clip_fade(2, 0.30, 0.20).unwrap();
        let d = st.clips[2].dur;
        let fade_mid_before = st.clips[2].fade_gain(d * 0.25);
        st.set_clip_speed(2, 4.0).unwrap();
        assert!((st.clips[2].fade_gain(d * 0.25) - fade_mid_before).abs() < 1e-6);

        // 分割：两段继承速度；右段偏移按速度前进（切口处动画接得上）
        let mut sp = VfxState::new();
        sp.split_all_layers_for_test();
        sp.select_only(2);
        let full = sp.clips[2].dur;
        sp.set_clip_speed(2, 2.0).unwrap();
        sp.clips[2].start = 0.0;
        sp.time = full * 0.5;
        let cut_msg = sp.split_selected().unwrap();
        assert!(cut_msg.contains("分割"), "{cut_msg}");
        let left = sp.clips[2].clone();
        let right = sp.clips.last().unwrap().clone();
        assert_eq!(left.speed, 2.0);
        assert_eq!(right.speed, 2.0);
        assert!((right.offset - (left.offset + left.dur * 2.0)).abs() < 1e-4, "right.offset={}", right.offset);
        // 切口处左右两段喂给特效的时间一致（动画连续）
        let at_cut_l = left.effect_time_at(left.dur);
        let at_cut_r = right.effect_time_at(0.0);
        assert!((at_cut_l - at_cut_r).abs() < 1e-4, "{at_cut_l} vs {at_cut_r}");

        // 复制 / 粘贴 / 阵列：速度跟着副本走
        let mut cp = VfxState::new();
        cp.split_all_layers_for_test();
        cp.select_only(2);
        cp.set_clip_speed(2, 2.5).unwrap();
        cp.duplicate_selected().unwrap();
        let last = cp.clips.len() - 1;
        assert_eq!(cp.clips[last].speed, 2.5);
        cp.select_only(2);
        cp.copy_selected().unwrap();
        cp.time = 0.5;
        cp.paste_clipboard().unwrap();
        assert_eq!(cp.clips.last().unwrap().speed, 2.5);
        cp.select_only(2);
        cp.duplicate_array(2, ArrayLayout::Row, 0.0).unwrap();
        assert!(cp.clips[cp.clips.len() - 2..].iter().all(|c| c.speed == 2.5));

        // 右键菜单：速度 ≠ 1× 才出现「速度归 1×」
        let items = cp.clip_menu_items(2);
        assert!(items.iter().any(|it| it.label.contains("速度归 1×") && it.label.contains("2.50×")), "菜单应有速度归 1×");
        cp.select_only(0);
        let items = cp.clip_menu_items(0);
        assert!(!items.iter().any(|it| it.label.contains("速度归 1×")), "原速片段不该有该菜单项");
    }

    // ── 第 35 轮：多选批量改属性 ──

    #[test]
    fn multi_selection_batch_edits_duration_offset_fades_speed_with_undo() {
        // 时长：整组一起设，按 0.05 取整、夹 0.05–30，淡入淡出跟着各自新时长夹紧
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.select_only(2);
        st.set_clip_fade(2, 0.50, 0.30).unwrap();
        st.set_clip_speed(2, 2.0).unwrap();
        st.select_many(vec![1, 2, 3], Some(2));
        assert_eq!(st.selected_list(), vec![1, 2, 3]);
        let orig_dur = st.clips[1].dur;
        st.last_param_undo = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        let msg = st.set_selected_duration(1.0).unwrap();
        assert!(msg.contains("3 个片段") && msg.contains("1.00 s"), "{msg}");
        assert!(st.clips[1..=3].iter().all(|c| (c.dur - 1.0).abs() < 1e-6));
        assert_eq!((st.clips[2].fade_in, st.clips[2].fade_out), (0.50, 0.30));
        assert_eq!(st.undo_label(), Some("批量改片段时长"));
        // 改短 → 淡入淡出按比例缩进新时长
        st.set_selected_duration(0.50).unwrap();
        let (fi, fo) = (st.clips[2].fade_in, st.clips[2].fade_out);
        assert!((fi + fo - 0.50).abs() < 1e-3, "fi={fi} fo={fo}");
        // 夹紧 + 非有限值报错
        st.set_selected_duration(99.0).unwrap();
        assert!(st.clips[1..=3].iter().all(|c| (c.dur - 30.0).abs() < 1e-6));
        st.set_selected_duration(-3.0).unwrap();
        // 先夹到 0.05 再按 snap_t 步长 0.02 取整 → 0.06（落在 0.05–30 内）
        assert!(st.clips[1..=3].iter().all(|c| (c.dur - 0.06).abs() < 1e-6), "dur={}", st.clips[1].dur);
        assert!(st.set_selected_duration(f32::NAN).unwrap_err().contains("有效数字"));
        // 一步撤销回到这轮调节之前
        st.last_param_undo = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        st.set_clip_speed(2, 2.0).unwrap();
        st.last_param_undo = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        let _ = st.set_selected_duration(0.50).unwrap();
        let u = st.undo();
        assert!(u.contains("批量改片段时长"), "{u}");
        // 撤销回到这步之前（前面夹到 0.06 的状态），不是被合并掉的中间值
        assert!((st.clips[1].dur - 0.06).abs() < 1e-4, "{} vs 0.06", st.clips[1].dur);
        let _ = orig_dur;
        // 单选的提示用组件名
        let mut s1 = VfxState::new();
        s1.split_all_layers_for_test();
        s1.select_only(2);
        let msg = s1.set_selected_duration(1.60).unwrap();
        assert!(msg.contains("体积火团") && msg.contains("1.60 s"), "{msg}");
        assert_eq!(s1.undo_label(), Some("改片段时长"));

        // 偏移：整组一起设，夹 0–60
        st.last_param_undo = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        let msg = st.set_selected_offset(0.4).unwrap();
        assert!(msg.contains("3 个片段") && msg.contains("0.40 s"), "{msg}");
        assert!(st.clips[1..=3].iter().all(|c| (c.offset - 0.4).abs() < 1e-6));
        assert_eq!(st.undo_label(), Some("批量改片段偏移"));
        st.set_selected_offset(-2.0).unwrap();
        assert!(st.clips[1..=3].iter().all(|c| c.offset == 0.0));
        st.set_selected_offset(999.0).unwrap();
        assert!(st.clips[1..=3].iter().all(|c| (c.offset - 60.0).abs() < 1e-6));
        assert!(st.set_selected_offset(f32::NAN).unwrap_err().contains("有效数字"));

        // 淡入淡出：多选只动改的那一侧，其余沿用；清零 / 重置速度也是整组
        let mut st2 = VfxState::new();
        st2.split_all_layers_for_test();
        st2.select_many(vec![1, 2, 3], Some(2));
        let msg = st2.set_selected_fades(Some(0.30), None).unwrap();
        assert!(msg.contains("3 个片段淡入设为 0.30 s"), "{msg}");
        assert!(st2.clips[1..=3].iter().all(|c| (c.fade_in - 0.30).abs() < 1e-5 && c.fade_out == 0.0));
        assert_eq!(st2.undo_label(), Some("批量调淡入淡出"));
        let msg = st2.set_selected_fades(None, Some(0.20)).unwrap();
        assert!(msg.contains("3 个片段淡出设为 0.20 s"), "{msg}");
        assert!(st2.clips[1..=3].iter().all(|c| (c.fade_in - 0.30).abs() < 1e-5 && (c.fade_out - 0.20).abs() < 1e-5));
        let msg = st2.set_selected_fades(Some(0.20), Some(0.20)).unwrap();
        assert!(msg.contains("淡入淡出设为 0.20 / 0.20 s"), "{msg}");
        // 短片段：淡入 + 淡出 超长按各自时长按比例缩
        st2.set_selected_duration(0.30).unwrap();
        st2.set_selected_fades(Some(0.40), Some(0.40)).unwrap();
        for c in &st2.clips[1..=3] {
            assert!((c.fade_in + c.fade_out - c.dur).abs() < 1e-3, "fi={} fo={} dur={}", c.fade_in, c.fade_out, c.dur);
        }
        // 单选仍走原来的 set_clip_fade 提示
        st2.select_only(2);
        st2.last_param_undo = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        let msg = st2.set_selected_fades(Some(0.10), None).unwrap();
        assert!(msg.contains("体积火团") && msg.contains("淡入 0.10 s"), "{msg}");
        assert_eq!(st2.undo_label(), Some("调淡入淡出"));

        // 速度：整组一起设成同一个倍率；0.01 取整、夹 0.10–8.00、NaN 按原速
        let mut st3 = VfxState::new();
        st3.split_all_layers_for_test();
        st3.select_many(vec![1, 2, 3], Some(2));
        let msg = st3.set_selected_speeds(2.0).unwrap();
        assert!(msg.contains("3 个片段速度设为 2.00×") && msg.contains("时间线时长不变"), "{msg}");
        assert!(st3.clips[1..=3].iter().all(|c| c.speed == 2.0));
        assert_eq!(st3.undo_label(), Some("批量调片段速度"));
        st3.set_selected_speeds(1.234).unwrap();
        assert!(st3.clips[1..=3].iter().all(|c| c.speed == 1.23));
        st3.set_selected_speeds(99.0).unwrap();
        assert!(st3.clips[1..=3].iter().all(|c| c.speed == 8.0));
        let msg = st3.set_selected_speeds(f32::NAN).unwrap();
        assert!(msg.contains("3 个片段速度设为 1.00×（原速）"), "{msg}");
        assert!(st3.clips[1..=3].iter().all(|c| c.speed == 1.0));
        // 单选仍走 set_clip_speed
        st3.select_only(2);
        let msg = st3.set_selected_speeds(2.0).unwrap();
        assert!(msg.contains("体积火团") && msg.contains("2.00×"), "{msg}");
        // 多选清除淡入淡出 / 归原速
        st3.select_many(vec![1, 2, 3], Some(2));
        st3.set_selected_fades(Some(0.2), Some(0.2)).unwrap();
        st3.set_selected_speeds(3.0).unwrap();
        let msg = st3.clear_selected_fades().unwrap();
        assert!(msg.contains("3 个片段"), "{msg}");
        assert!(st3.clips[1..=3].iter().all(|c| c.fade_in == 0.0 && c.fade_out == 0.0));
        let msg = st3.reset_selected_speeds().unwrap();
        assert!(msg.contains("3 个片段"), "{msg}");
        assert!(st3.clips[1..=3].iter().all(|c| c.speed == 1.0));
        // 没选片段 → 全部报错
        st3.clear_selection();
        for e in [
            st3.set_selected_duration(1.0).unwrap_err(),
            st3.set_selected_offset(0.1).unwrap_err(),
            st3.set_selected_fades(Some(0.1), None).unwrap_err(),
            st3.set_selected_speeds(2.0).unwrap_err(),
            st3.set_selected_curve(1).unwrap_err(),
            st3.set_selected_reverse(true).unwrap_err(),
            st3.reset_selected_motion().unwrap_err(),
        ] {
            assert!(e.contains("先在时间线上点选"), "{e}");
        }
    }

    /// 第 36 轮：速度曲线（渐快 / 渐慢 / 缓入缓出）+ 倒放——映射公式、落盘往返、单多选撤销、分割衔接、菜单。
    #[test]
    fn speed_curve_and_reverse_map_persist_undo_split_and_menu() {
        // 每条曲线都从 0 走到 1（整段跨过的特效时间 = 速度 × 时长，不变），但中途进度不同
        for cv in 0u8..4 {
            assert!((paint::curve_progress(cv, 0.0)).abs() < 1e-6, "cv={cv}");
            assert!((paint::curve_progress(cv, 1.0) - 1.0).abs() < 1e-5, "cv={cv}");
            assert!((paint::curve_progress(cv, 1.6) - 1.0).abs() < 1e-5, "越界夹到 1，cv={cv}");
        }
        // 渐快：前半段走得少（0.5 → 0.325）；渐慢：前半段走得多（0.5 → 0.675）；缓入缓出：中点正好一半
        assert!((paint::curve_progress(1, 0.5) - 0.325).abs() < 1e-5);
        assert!((paint::curve_progress(2, 0.5) - 0.675).abs() < 1e-5);
        assert!((paint::curve_progress(3, 0.5) - 0.5).abs() < 1e-5);
        assert!(paint::curve_progress(3, 0.25) < 0.25, "缓入：前段慢");
        assert!(paint::curve_progress(3, 0.75) > 0.75 - 0.5 && paint::curve_progress(3, 0.75) > 0.75);
        // 非法曲线号按匀速
        assert!((paint::curve_progress(9, 0.5) - 0.5).abs() < 1e-6);
        assert_eq!(VfxClip::clamp_curve(7), 3);
        assert_eq!(VfxClip::curve_name(0), "匀速");
        assert_eq!(VfxClip::curve_name(1), "渐快");
        assert_eq!(VfxClip::curve_name(2), "渐慢");
        assert_eq!(VfxClip::curve_name(3), "缓入缓出");

        // 片段映射：速度 2.0、时长 1.0、渐快、偏移 0.5
        // local=0 → 0.5；local=0.5 → 0.5 + 2×1×0.325 = 1.15；local=1 → 0.5 + 2 = 2.5
        let mut st = VfxState::new();
        st.select(0);
        st.split_all_layers_for_test();
        st.select_only(2);
        fn sep(st: &mut VfxState) {
            // 断开 700 ms 参数合并窗口：让每次不同的操作各记一步撤销
            st.last_param_undo = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        }
        let _ = st.set_clip_speed(2, 2.0).unwrap();
        assert!((st.clips[2].effect_time_at(0.0) - 0.0).abs() < 1e-5);
        assert!((st.clips[2].effect_time_at(st.clips[2].dur) - 2.0 * st.clips[2].dur).abs() < 1e-4);
        sep(&mut st);
        let msg = st.set_selected_curve(1).unwrap();
        assert!(msg.contains("体积火团") && msg.contains("渐快"), "{msg}");
        assert_eq!(st.clips[2].curve, 1);
        assert_eq!(st.undo_label(), Some("调片段速度曲线"));
        let d = st.clips[2].dur;
        let mid = st.clips[2].effect_time_at(d * 0.5);
        assert!((mid - 2.0 * d * 0.325).abs() < 1e-3, "渐快前半段慢，mid={mid}");
        // 倒放：开头从窗口末尾（速度 × 时长）出发，结尾回到 offset 0
        sep(&mut st);
        let msg = st.set_selected_reverse(true).unwrap();
        assert!(msg.contains("体积火团") && msg.contains("倒放"), "{msg}");
        assert!(st.clips[2].reverse);
        assert_eq!(st.undo_label(), Some("倒放片段"));
        assert!((st.clips[2].effect_time_at(0.0) - 2.0 * d).abs() < 1e-4);
        assert!((st.clips[2].effect_time_at(d * 0.5) - 2.0 * d * 0.675).abs() < 1e-3);
        assert!(st.clips[2].effect_time_at(d).abs() < 1e-4);
        // 倒退预览与片段时间轴对称（倒放后本地 0 对应正向本地 dur）
        // 撤销：先撤回倒放，再撤回曲线
        assert!(st.undo().contains("倒放片段"));
        assert!(!st.clips[2].reverse);
        assert_eq!(st.clips[2].curve, 1);
        assert!(st.undo().contains("调片段速度曲线"));
        assert_eq!(st.clips[2].curve, 0);
        assert_eq!(st.clips[2].speed, 2.0);
        // 同一条曲线再设一次：不重复记撤销
        st.set_selected_curve(2).unwrap();
        let u = st.undo_len();
        let msg = st.set_selected_curve(2).unwrap();
        assert!(msg.contains("渐慢"), "{msg}");
        assert_eq!(st.undo_len(), u, "无变化不记撤销");

        // 多选：3 段一起设「缓入缓出」+ 倒放；一次撤销整组退回
        sep(&mut st);
        st.select_many(vec![1, 2, 3], Some(2));
        let msg = st.set_selected_curve(3).unwrap();
        assert!(msg.contains("3 个片段") && msg.contains("缓入缓出"), "{msg}");
        assert!(st.clips[1..=3].iter().all(|c| c.curve == 3));
        assert_eq!(st.undo_label(), Some("批量调速度曲线"));
        sep(&mut st);
        let msg = st.set_selected_reverse(true).unwrap();
        assert!(msg.contains("3 个片段") && msg.contains("倒放"), "{msg}");
        assert!(st.clips[1..=3].iter().all(|c| c.reverse));
        assert_eq!(st.undo_label(), Some("批量倒放片段"));
        sep(&mut st);
        let msg = st.set_selected_reverse(false).unwrap();
        assert!(msg.contains("恢复正向"), "{msg}");
        assert!(st.clips[1..=3].iter().all(|c| !c.reverse));
        // 恢复原速 · 匀速 · 正向（多选整组）
        sep(&mut st);
        let _ = st.set_selected_speeds(1.5).unwrap();
        sep(&mut st);
        let msg = st.reset_selected_motion().unwrap();
        assert!(msg.contains("3 个片段") && msg.contains("1.00×"), "{msg}");
        assert!(st.clips[1..=3]
            .iter()
            .all(|c| c.speed == 1.0 && c.curve == 0 && !c.reverse));
        assert_eq!(st.undo_label(), Some("重置片段速度与曲线"));

        // 落盘往返：curve / reverse 随工程走，读回还原
        st.select_only(2);
        let _ = st.set_clip_speed(2, 1.5).unwrap();
        let _ = st.set_selected_curve(3).unwrap();
        let _ = st.set_selected_reverse(true).unwrap();
        let docs = st.clip_docs();
        assert_eq!((docs[2].curve, docs[2].reverse), (3, true));
        let mut st2 = VfxState::new();
        st2.select(0);
        st2.clips_from_docs(&docs);
        assert_eq!((st2.clips[2].curve, st2.clips[2].reverse), (3, true));
        assert_eq!(st2.clips[2].speed, 1.5);
        // 渲染用片段也带上了
        assert_eq!(st2.render_clips()[2].curve, 3);
        assert!(st2.render_clips()[2].reverse);
        // 老档（curve / reverse 缺省）→ 匀速正向
        let mut old = docs.clone();
        old[2].curve = 0;
        old[2].reverse = false;
        st2.clips_from_docs(&old);
        assert_eq!((st2.clips[2].curve, st2.clips[2].reverse), (0, false));

        // 分割衔接（正向 + 渐快）：切口处特效时间连续 —— 右段 offset = 左段末尾的特效时间
        let mut st3 = VfxState::new();
        st3.select(0);
        st3.split_all_layers_for_test();
        st3.select_only(2);
        st3.time = st3.clips[2].start + 0.60; // 0.60 / 1.20 = 0.5
        let _ = st3.set_selected_curve(1).unwrap();
        let d0 = st3.clips[2].dur;
        let at_cut = st3.clips[2].effect_time_at(0.60);
        let before = st3.undo_len();
        st3.split_selected().unwrap();
        assert_eq!(st3.undo_len(), before + 1);
        let right = st3.clips.last().unwrap().clone();
        assert_eq!(right.curve, 1);
        assert!(!right.reverse);
        assert!(
            (right.offset - at_cut).abs() < 1e-3,
            "右段偏移应等于切口时间 {at_cut}，实际 {}",
            right.offset
        );
        assert!((right.dur - (d0 - 0.60)).abs() < 1e-3);
        // 倒放片段分割：右段从切口时间倒着走，起点仍是切口时间
        let mut st4 = VfxState::new();
        st4.select(0);
        st4.split_all_layers_for_test();
        st4.select_only(2);
        st4.time = st4.clips[2].start + 0.60;
        let _ = st4.set_selected_reverse(true).unwrap();
        st4.split_selected().unwrap();
        let r4 = st4.clips.last().unwrap().clone();
        assert!(r4.reverse);
        let d4 = r4.dur;
        let cut4 = st4.clips[st4.clips.len() - 2].effect_time_at(0.60);
        assert!(
            (r4.effect_time_at(0.0) - cut4).abs() < 1e-3,
            "倒放右段应从切口时间 {} 出发，实际 {}",
            cut4,
            r4.effect_time_at(0.0)
        );
        assert!((r4.effect_time_at(d4) - r4.offset).abs() < 1e-4);

        // 右键菜单：有「倒放此片段」，倒放/曲线/变速后出现「恢复原速 · 匀速 · 正向」
        let mut st5 = VfxState::new();
        st5.select(0);
        st5.split_all_layers_for_test();
        st5.select_only(2);
        let items = st5.clip_menu_items(2);
        assert!(items.iter().any(|it| it.label.contains("倒放此片段")), "应有倒放菜单项");
        assert!(
            !items.iter().any(|it| it.label.contains("恢复原速 · 匀速 · 正向")),
            "原速匀速正向不该有复原项"
        );
        let _ = st5.set_selected_curve(2).unwrap();
        let items = st5.clip_menu_items(2);
        assert!(items.iter().any(|it| it.label.contains("恢复原速 · 匀速 · 正向") && it.label.contains("渐慢")));
        let _ = st5.set_selected_reverse(true).unwrap();
        let items = st5.clip_menu_items(2);
        assert!(items.iter().any(|it| it.label.contains("取消倒放")), "倒放后菜单应能取消");
    }

    #[test]
    fn s40_fade_out_curve_mix_and_expand_crossfade_undo() {
        // 入 / 出曲线独立：入「缓起」+ 出「缓落」混搭
        let w = crate::vfx_render::clip_fade_weight_2(2.0, 1.5, 1.0, 1.0, 2, 3);
        assert!((w - 0.75).abs() < 1e-6, "混搭淡出缓落应剩 75%，实际 {w}");
        let w_same = crate::vfx_render::clip_fade_weight_2(2.0, 1.5, 1.0, 1.0, 2, 2);
        assert!((w_same - 0.25).abs() < 1e-6);
        assert!((w - w_same).abs() > 0.4, "淡出曲线独立后中段权重应明显不同");
        let w_in = crate::vfx_render::clip_fade_weight_2(2.0, 0.25, 1.0, 1.0, 2, 3);
        assert!((w_in - 0.0625).abs() < 1e-6, "淡入阶段只受入曲线影响");

        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.select_only(2);
        let _ = st.set_clip_fade(2, 0.45, 0.35).unwrap();
        st.last_param_undo = None;
        let _ = st.set_selected_fade_curve(2).unwrap();
        st.last_param_undo = None;
        let m = st.set_selected_fade_out_curve(Some(3)).unwrap();
        assert!(m.contains("淡出曲线"), "{m}");
        assert_eq!(st.clips[2].fade_curve, 2);
        assert_eq!(st.clips[2].fade_out_curve, Some(3));
        assert_eq!(st.clips[2].out_fade_curve(), 3);
        // 局部 0.175（淡入中段，剩 0.175/0.45 = 0.3889 → 缓起平方）
        let gi = st.clips[2].fade_gain(0.175);
        assert!((gi - (0.175_f32 / 0.45).powi(2)).abs() < 1e-5);
        // 局部 1.025（距尾 0.175 → 剩余比 0.5 → 淡出「缓落」= 0.75）
        let go = st.clips[2].fade_gain(1.2 - 0.175);
        assert!((go - 0.75).abs() < 1e-5, "go={go}");
        // 渲染用片段也带出曲线
        assert_eq!(st.render_clips()[2].fade_out_curve, Some(3));
        // 记录在撤销栈并写进片段文档
        assert_eq!(st.undo_label(), Some("调淡出曲线"));
        let docs = st.clip_docs();
        assert_eq!(docs[2].fade_out_curve, Some(3));
        assert_eq!(docs[2].fade_curve, 2);
        // 撤销：淡出曲线回到 None（仍然跟随入曲线）
        let u = st.undo();
        assert!(u.contains("淡出曲线"), "{u}");
        assert_eq!(st.clips[2].fade_out_curve, None);
        assert_eq!(st.clips[2].fade_curve, 2);
        assert!((st.clips[2].fade_gain(1.2 - 0.175) - 0.25).abs() < 1e-5);
        // 再设置「跟随入」回到 None，不记新撤销
        st.last_param_undo = None;
        let _ = st.set_selected_fade_out_curve(Some(3)).unwrap();
        st.last_param_undo = None;
        let depth = st.undo_stack.len();
        let m2 = st.set_selected_fade_out_curve(None).unwrap();
        assert!(m2.contains("跟随入") || m2.contains("跟随"), "{m2}");
        assert_eq!(st.clips[2].fade_out_curve, None);
        assert_eq!(st.undo_stack.len(), depth + 1, "从独立曲线切回「跟随入」也要记一步撤销");
        let u2 = st.undo();
        assert!(u2.contains("淡出曲线"), "{u2}");
        assert_eq!(st.clips[2].fade_out_curve, Some(3), "撤销回到独立出曲线");
        st.last_param_undo = None;
        let _ = st.set_selected_fade_out_curve(None).unwrap();
        let depth2 = st.undo_stack.len();
        let _ = st.set_selected_fade_out_curve(None).unwrap();
        assert_eq!(st.undo_stack.len(), depth2, "已经是「跟随入」时不重复记撤销");
        // 读回：出曲线随文档走
        let mut back = VfxState::new();
        back.clips_from_docs(&docs);
        assert_eq!(back.clips[2].fade_out_curve, Some(3));
        assert_eq!(back.clips[0].fade_out_curve, None);
        // 老档 / 破坏值：None 跟随入；越界夹到 3
        let mut dirty = docs.clone();
        dirty[2].fade_out_curve = Some(99);
        dirty[1].fade_out_curve = None;
        let mut b2 = VfxState::new();
        b2.clips_from_docs(&dirty);
        assert_eq!(b2.clips[2].fade_out_curve, Some(3));
        assert!(b2.clips[1].fade_out_curve.is_none());

        // 展开式交叉淡化：两段各往交界延伸，重叠 = 过渡秒数，总跨度基本不变
        let mut x = VfxState::new();
        x.split_all_layers_for_test();
        x.clips[2].start = 0.0;
        x.clips[2].dur = 1.2;
        x.clips[3].start = 1.25;
        x.clips[3].dur = 1.2;
        x.select_only(2);
        let before_a_dur = x.clips[2].dur;
        let before_b_dur = x.clips[3].dur;
        let before_end = x.clips[3].end();
        let depth = x.undo_stack.len();
        let msg = x.expand_crossfade_selected(0.30).unwrap();
        assert!(msg.contains("展开式交叉淡化"), "{msg}");
        assert!(msg.contains("总长不变"), "{msg}");
        let a = &x.clips[2];
        let b = &x.clips[3];
        assert!(a.dur > before_a_dur + 0.10, "前段应延长：{} → {}", before_a_dur, a.dur);
        assert!(b.start < 1.25 - 0.10, "后段应提前：{}", b.start);
        assert!(b.dur > before_b_dur + 0.10, "后段应补回时长：{} → {}", before_b_dur, b.dur);
        let overlap = a.end() - b.start;
        assert!((overlap - 0.30).abs() < 0.021, "重叠应≈0.30，实际 {overlap}");
        assert!((a.fade_out - 0.30).abs() < 0.021, "前段淡出 = 过渡秒数：{}", a.fade_out);
        assert!((b.fade_in - 0.30).abs() < 0.021, "后段淡入 = 过渡秒数：{}", b.fade_in);
        assert!(
            (x.clips[3].end() - before_end).abs() < 0.03,
            "整体跨度基本不变：{before_end} → {}",
            x.clips[3].end()
        );
        assert_eq!(x.undo_stack.len(), depth + 1);
        assert_eq!(x.undo_label(), Some("展开式交叉淡化"));
        let u = x.undo();
        assert!(u.contains("展开式交叉淡化"), "{u}");
        assert!((x.clips[2].dur - before_a_dur).abs() < 1e-4);
        assert!((x.clips[3].start - 1.25).abs() < 1e-4);
        assert!((x.clips[3].dur - before_b_dur).abs() < 1e-4);
        // 再次展开同样参数：已经重叠到 0.30 → 不再继续变
        let _ = x.expand_crossfade_selected(0.30).unwrap();
        let msg_same = x.expand_crossfade_selected(0.30).unwrap();
        assert!(msg_same.contains("已经是展开式交叉淡化"), "{msg_same}");
        // 后面没有更晚的片段 → 明确报错
        let mut single = VfxState::new();
        single.split_all_layers_for_test();
        single.select_only(7);
        let err = single.expand_crossfade_selected(0.30).unwrap_err();
        assert!(err.contains("后面没有起点更晚的片段"), "{err}");
    }

    #[test]
    fn s40_loop_range_playback_wrap_reverse_and_export_follow() {
        let mut st = VfxState::new();
        assert!(st.loop_range().is_none());
        st.time = 0.20;
        let m1 = st.set_loop_in();
        assert!(m1.contains("循环入点") && m1.contains("0.20"), "{m1}");
        assert!(st.loop_on && st.looping);
        // 入点设完还没设出点前：区间默认到时间线末尾 1.20
        assert_eq!(st.loop_range(), Some((0.20, 1.20)));
        st.time = 1.00;
        let m2 = st.set_loop_out();
        assert!(m2.contains("循环出点") && m2.contains("1.00"), "{m2}");
        assert_eq!(st.loop_range(), Some((0.20, 1.00)));
        // 导出时长默认跟区间长度 0.80 s
        assert!((st.export.seconds - 0.80).abs() < 1e-5, "{}", st.export.seconds);

        // 正向播放越过出点 → 回到入点内的对应位置
        st.playing = true;
        st.looping = true;
        st.reverse_play = false;
        st.time = 0.20;
        st.tick(0.95); // .20 + .95 = 1.15 → .20 + .95 % .80 = .35
        assert!((st.time - 0.35).abs() < 1e-4, "time={}", st.time);
        // 反向播放越过入点 → 从出点往回收
        st.reverse_play = true;
        st.tick(0.40); // .35 - .40 = -.05 → 1.00 - .25 = .75
        assert!((st.time - 0.75).abs() < 1e-4, "time={}", st.time);
        // 大 dt 仍然落在区间内
        st.reverse_play = false;
        st.time = 0.35;
        st.tick(2.30); // 2.65 → .20 + 2.45 % .80 = .25
        assert!((st.time - 0.25).abs() < 1e-4, "time={}", st.time);
        assert!(st.time >= 0.20 - 1e-4 && st.time <= 1.00 + 1e-4);
        // 暂停时 tick 不动
        st.playing = false;
        let t0 = st.time;
        st.tick(0.5);
        assert_eq!(st.time, t0);
        // 区间循环关闭时整条时间线循环，但 0.80 s 导出时长仍保留
        st.loop_on = false;
        st.playing = true;
        st.time = 1.15;
        st.tick(0.10); // dur 1.20 → 1.25 绕回 .05
        assert!((st.time - 0.05).abs() < 1e-4, "time={}", st.time);
        assert!((st.export.seconds - 0.80).abs() < 1e-5);

        // 清除区间
        let m3 = st.clear_loop();
        assert!(m3.contains("清除"), "{m3}");
        assert!(st.loop_range().is_none() && !st.loop_on);
        // 拖入点 / 出点过近（< 0.05 s）→ 不形成区间
        st.loop_a = 0.50;
        st.loop_b = 0.52;
        assert!(st.loop_range().is_none());
        // 出点设得比入点早 → 自动把入点归零，保证有效区间
        st.loop_a = 0.80;
        st.loop_b = 0.0;
        st.time = 0.30;
        let _ = st.set_loop_out();
        let rng = st.loop_range().unwrap();
        assert!(rng.1 > rng.0 + 0.05 && (rng.1 - 0.30).abs() < 1e-4, "{rng:?}");
    }

    #[test]
    fn s40_keys_add_remove_split_copy_persist_and_render() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.select_only(2);
        assert_eq!(st.clips[2].layer_name(false), "体积火团");
        assert_eq!(st.clips[2].dur, 1.2);
        st.time = 0.30;
        let m = st.add_key_for_selected(0, 0.40).unwrap();
        assert!(m.contains("关键帧"), "{m}");
        st.time = 0.90;
        let _ = st.add_key_for_selected(0, 1.00).unwrap();
        st.time = 0.60;
        let _ = st.add_key_for_selected(1, 1.80).unwrap();
        assert_eq!(st.clips[2].key_count(0), 2);
        assert_eq!(st.clips[2].key_count(1), 1);
        assert_eq!(st.clips[2].key_count(2), 0);
        // 线性插值 + 两端保持
        assert!((st.clips[2].key_value(0, 0.60).unwrap() - 0.70).abs() < 1e-5);
        assert!((st.clips[2].key_value(0, 0.10).unwrap() - 0.40).abs() < 1e-5);
        assert!((st.clips[2].key_value(0, 1.10).unwrap() - 1.00).abs() < 1e-5);
        assert!(st.clips[2].key_value(2, 0.60).is_none());
        assert!((st.selected_key_value(0, 0.60).unwrap() - 0.70).abs() < 1e-5);
        assert_eq!(st.undo_label(), Some("打关键帧"));
        // 渲染用片段带出关键帧；弱化 / 放大 / 色相 / 亮度按插值生效
        let rc = st.render_clips();
        assert_eq!(rc[2].keys.len(), 3);
        assert!((paint::key_frame_value(&rc[2].keys, 0, 0.60).unwrap() - 0.70).abs() < 1e-5);
        // 同一位置再打 → 替换值不增加个数
        st.last_param_undo = None;
        st.time = 0.90;
        let _ = st.add_key_for_selected(0, 0.80).unwrap();
        assert_eq!(st.clips[2].key_count(0), 2);
        assert!((st.clips[2].key_value(0, 0.90).unwrap() - 0.80).abs() < 1e-5);
        // 撤销一次 → 回到 1.00
        let u = st.undo();
        assert!(u.contains("关键帧"), "{u}");
        assert!((st.clips[2].key_value(0, 0.90).unwrap() - 1.00).abs() < 1e-5);
        // 删最近关键帧（播放头 ±0.08 s 内）
        st.time = 0.92;
        let _ = st.remove_key_near_playhead(0).unwrap();
        assert_eq!(st.clips[2].key_count(0), 1);
        st.time = 0.60;
        let err = st.remove_key_near_playhead(0).unwrap_err();
        assert!(err.contains("附近") || err.contains("没有"), "{err}");
        // 清空关键帧（可撤销；与上一操作隔开 700 ms 合并窗口）
        st.last_param_undo = None;
        let _ = st.clear_selected_keys().unwrap();
        assert!(st.clips[2].keys.is_empty());
        let u = st.undo();
        assert!(u.contains("清空关键帧") || u.contains("关键帧"), "{u}");
        assert!(st.clips[2].key_count(1) == 1);

        // 分割拆分关键帧：左段留 ≤ 切口，右段时间减切口
        let mut sp = VfxState::new();
        sp.split_all_layers_for_test();
        sp.select_only(2);
        sp.time = 0.30;
        let _ = sp.add_key_for_selected(0, 0.40).unwrap();
        sp.time = 0.90;
        let _ = sp.add_key_for_selected(0, 1.00).unwrap();
        sp.time = 0.60;
        let _ = sp.split_selected().unwrap();
        assert_eq!(sp.clips.len(), 9);
        let left_cut = sp.clips[2].dur;
        assert!((left_cut - 0.60).abs() < 1e-3, "left dur={left_cut}");
        assert!(sp.clips[2].keys.iter().all(|k| k.t <= left_cut + 1e-3));
        assert_eq!(sp.clips[2].key_count(0), 1);
        let right = sp.clips.last().unwrap();
        assert_eq!(right.key_count(0), 1);
        let rk = right.keys.iter().find(|k| k.prop == 0).unwrap();
        assert!((rk.t - (0.90 - left_cut)).abs() < 0.02, "rk.t={}", rk.t);
        assert!((rk.v - 1.00).abs() < 1e-5);

        // 复制片段带上关键帧
        let mut cp = VfxState::new();
        cp.split_all_layers_for_test();
        cp.select_only(2);
        cp.time = 0.30;
        let _ = cp.add_key_for_selected(0, 0.40).unwrap();
        cp.time = 0.90;
        let _ = cp.add_key_for_selected(0, 1.00).unwrap();
        cp.time = 0.60;
        let _ = cp.duplicate_selected().unwrap();
        let last = cp.clips.last().unwrap();
        assert_eq!(last.key_count(0), 2, "复制的片段应带上关键帧");

        // 落盘往返；老档 keys 为空
        let docs = cp.clip_docs();
        assert_eq!(docs[2].keys.len(), 2);
        let mut back = VfxState::new();
        back.clips_from_docs(&docs);
        assert_eq!(back.clips[2].key_count(0), 2);
        assert!((back.clips[2].key_value(0, 0.60).unwrap() - 0.70).abs() < 1e-5);
        let mut old = docs.clone();
        old[2].keys.clear();
        let mut b2 = VfxState::new();
        b2.clips_from_docs(&old);
        assert!(b2.clips[2].keys.is_empty());
        // 关键帧值越界夹进属性范围（强度 0–1、大小 0.05–4）
        let mut wild = docs.clone();
        wild[2].keys = vec![
            editor_core::project::VfxKeyDoc { prop: 0, t: 0.2, v: 9.0 },
            editor_core::project::VfxKeyDoc { prop: 1, t: 0.2, v: -3.0 },
            editor_core::project::VfxKeyDoc { prop: 9, t: 0.2, v: 1.0 },
        ];
        let mut b3 = VfxState::new();
        b3.clips_from_docs(&wild);
        let k0 = b3.clips[2].keys.iter().find(|k| k.prop == 0).unwrap();
        let k1 = b3.clips[2].keys.iter().find(|k| k.prop == 1).unwrap();
        assert!((k0.v - 1.0).abs() < 1e-5, "k0={}", k0.v);
        assert!((k1.v - 0.05).abs() < 1e-5, "k1={}", k1.v);
        assert!(b3.clips[2].keys.iter().all(|k| k.prop < KEY_PROP_COUNT as u8));
    }

    #[test]
    fn s40_group_lock_blocks_edits_and_roundtrips() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        // 未多选不能打组
        st.select_only(0);
        let err = st.group_selected().unwrap_err();
        assert!(err.contains("至少两个"), "{err}");
        st.select_many(vec![0usize, 1], Some(0));
        let m = st.group_selected().unwrap();
        assert!(m.contains("组"), "{m}");
        let gid = st.clips[0].group;
        assert!(gid != 0 && st.clips[1].group == gid);
        assert!(st.clips[2].group == 0);
        assert!(st.clip_menu_items(0).iter().any(|it| it.label.contains("取消打组")));
        // 取消打组
        st.select_only(0);
        let m2 = st.ungroup_selected().unwrap();
        assert!(m2.contains("取消打组") || m2.contains("拆分"), "{m2}");
        assert_eq!(st.clips[0].group, 0);
        assert_eq!(st.clips[1].group, 0);

        // 锁定：菜单出现「解锁」，所有编辑操作被拦且不产生撤销
        st.select_only(3);
        let mm = st.set_selected_locked(true).unwrap();
        assert!(mm.contains("锁定"), "{mm}");
        assert!(st.clips[3].locked);
        assert!(st.clip_menu_items(3).iter().any(|it| it.label.contains("解锁")));
        let u1 = st.undo_len();
        let dur0 = st.clips[3].dur;
        st.time = 0.5;
        assert!(st.delete_selected().is_err());
        assert!(st.split_selected().is_err());
        assert!(st.nudge_selected(1, 0.1).is_err());
        assert!(st.set_selected_duration(2.0).is_err());
        assert!(st.set_selected_offset(0.3).is_err());
        assert!(st.set_selected_fades(Some(0.2), Some(0.2)).is_err());
        assert!(st.set_clip_fade(3, 0.2, 0.2).is_err());
        assert!(st.set_selected_fade_curve(1).is_err());
        assert!(st.set_selected_fade_out_curve(Some(2)).is_err());
        assert!(st.set_selected_speeds(1.5).is_err());
        assert!(st.set_clip_speed(3, 2.0).is_err());
        assert!(st.set_selected_curve(1).is_err());
        assert!(st.set_selected_reverse(true).is_err());
        assert!(st.reset_selected_motion().is_err());
        assert!(st.clear_selected_fades().is_err());
        assert_eq!(st.clips.len(), 8);
        assert_eq!(st.clips[3].dur, dur0);
        assert_eq!(st.clips[3].fade_in, 0.0);
        assert_eq!(st.clips[3].fade_curve, 0);
        assert_eq!(st.undo_len(), u1, "锁定时被拦截的操作不应新增撤销");

        // 解锁后可删
        st.select_only(3);
        let _ = st.set_selected_locked(false).unwrap();
        assert!(!st.clips[3].locked);
        assert!(st.delete_selected().is_ok());
        assert_eq!(st.clips.len(), 7);

        // 多选总长（右栏摘要）：3 段 × 1.20 s = 3.60 s
        st.select_many(vec![0usize, 1, 2], Some(1));
        let total: f32 = st.selected_list().iter().filter_map(|&i| st.clips.get(i)).map(|c| c.dur).sum();
        assert!((total - 3.60).abs() < 1e-4, "total={total}");

        // 落盘往返：group / locked 随工程走
        let mut p = VfxState::new();
        p.split_all_layers_for_test();
        p.select_many(vec![0usize, 1, 2], Some(0));
        let _ = p.group_selected().unwrap();
        let g = p.clips[0].group;
        p.select_only(4);
        let _ = p.set_selected_locked(true).unwrap();
        let docs = p.clip_docs();
        assert_eq!(docs[0].group, g);
        assert_eq!(docs[1].group, g);
        assert_eq!(docs[2].group, g);
        assert!(docs[4].locked);
        assert!(!docs[0].locked);
        let mut q = VfxState::new();
        q.clips_from_docs(&docs);
        assert_eq!(q.clips[0].group, g);
        assert_eq!(q.clips[2].group, g);
        assert!(q.clips[4].locked);
        assert!(!q.clips[3].locked);
        // 载入后 next_group_id 要越过已有组号，再打新组不撞号
        q.select_many(vec![5usize, 6], Some(5));
        let _ = q.group_selected().unwrap();
        assert!(q.clips[5].group > g && q.clips[5].group == q.clips[6].group);
    }

    #[test]
    fn s41_external_library_has_over_a_thousand_unique_effects_with_layers() {
        let lib = crate::vfx_lib::lib();
        assert!(lib.effects.len() >= 1000, "外部特效 {} 套", lib.effects.len());
        let st = VfxState::new();
        assert_eq!(st.effects.len(), KIND_KEYS.len() + lib.effects.len());
        let mut seen = std::collections::HashSet::new();
        for (i, e) in lib.effects.iter().enumerate() {
            assert!(!e.key.is_empty() && seen.insert(e.key), "重复/空 key: {}", e.key);
            assert!(!e.name.trim().is_empty(), "空名称: {}", e.key);
            assert!(e.dur.is_finite() && e.dur > 0.05 && e.dur <= 60.0, "{} dur={}", e.key, e.dur);
            let kind = KIND_KEYS.len() + i;
            let layers = paint::layers_of(kind);
            assert!(!layers.is_empty(), "{} 没有组件", e.key);
            for l in layers {
                assert!(l.track <= 2, "{} 组件 {} 轨道 {}", e.key, l.name, l.track);
            }
            assert_eq!(kind_of_key(e.key), Some(kind));
            assert_eq!(key_of_kind(kind), e.key);
        }
        // 三个来源都有：引擎 / 序列帧 / 像素
        assert!(lib.effects.iter().any(|e| e.source == 1));
        assert!(lib.effects.iter().any(|e| e.source == 2));
        assert!(lib.effects.iter().any(|e| e.source == 3));
        // 导出文件名前缀对任何外部 key 都安全且不重复
        let stem = export_stem(KIND_KEYS.len());
        assert!(!stem.is_empty() && stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'));
        let km = kind_of_key("effekseer:Pierre02_130/FireBall").unwrap();
        assert!(export_stem(km).contains("FireBall") && !export_stem(km).contains('/') && !export_stem(km).contains(':'));
    }

    #[test]
    fn s45_engine_color_channels_fill_omitted_255() {
        let lib = crate::vfx_lib::lib();
        let by = |k: &str| lib.effects.iter().find(|e| e.key == k).expect(k);
        // 省略的通道按 255 补齐：FireVariation 只写了 G=160 / B=96 → R=255，A 取随机中心值
        let fl = by("effekseer:Pierre01_130/Flame");
        let fv = fl
            .layers
            .iter()
            .find(|l| l.c0 == [255, 160, 96, 160])
            .expect("Flame 的 FireVariation 应为暖橙 (255,160,96,160)");
        assert_eq!(fv.c1, [255, 160, 96, 160]);
        assert_eq!(fl.accent, [255, 160, 80]);
        // 固定色：FireBall 的 Wind = (R=255 省略, G=96, B=32)
        let fb = by("effekseer:Pierre02_130/FireBall");
        assert_eq!(fb.layers[0].c0, [255, 96, 32, 255]);
        // 环取最不透明的一组：Laser Base 中心透明、内缘蓝 → [0,128,255,255]
        let bl = by("effekseer:AndrewFM01/blue_laser");
        assert!(bl.layers.iter().any(|l| l.c0 == [0, 128, 255, 255]));
        // 全库：绝大多数引擎层不再是纯白
        let colored = lib
            .effects
            .iter()
            .filter(|e| e.source == 1)
            .flat_map(|e| e.layers.iter())
            .filter(|l| l.c0 != [255, 255, 255, 255] || l.c1 != [255, 255, 255, 255])
            .count();
        assert!(colored >= 1400, "带源色的引擎层只有 {} 层", colored);
    }

    #[test]
    fn s41_external_effect_select_add_component_and_clip_roundtrip() {
        let mut st = VfxState::new();
        let kind = kind_of_key("effekseer:Pierre02_130/FireBall").expect("FireBall 在库里");
        assert!(kind >= KIND_KEYS.len());
        assert!(st.select_by_key("effekseer:Pierre02_130/FireBall"));
        st.split_all_layers_for_test();
        st.playing = false;
        assert_eq!(st.selected, kind);
        assert_eq!(st.clips.len(), paint::layers_of(kind).len());
        assert!(st.clips.iter().all(|c| c.kind == kind));
        // 组件库给外部特效加一段：带层掩码、带所属特效 key，占 3 条轨道之一
        st.time = 0.42;
        let ci = st.add_component(kind, 0, st.time);
        assert!(ci < st.clips.len());
        let c = &st.clips[ci];
        assert_eq!(c.kind, kind);
        assert_eq!(c.layer, 0);
        assert!(c.track() <= 2);
        assert_eq!(c.params.layers, 1);
        assert_eq!(c.params.kind, kind);
        assert!(st.render_clips().iter().any(|r| r.params.kind == kind && r.params.layers == 1));
        // 时间线片段落盘 → 读回到另一个状态（外部特效与层名按 key 对回去）
        let docs = st.clip_docs();
        let ext_docs: Vec<_> = docs.iter().filter(|d| d.kind == key_of_kind(kind)).collect();
        assert!(ext_docs.len() >= 2);
        assert!(ext_docs.iter().all(|d| !d.layer.is_empty()));
        let mut q = VfxState::new();
        q.clips_from_docs(&docs);
        assert_eq!(q.clips.len(), st.clips.len());
        let restored: Vec<_> = q.clips.iter().filter(|c| c.kind == kind).collect();
        assert_eq!(restored.len(), st.clips.iter().filter(|c| c.kind == kind).count());
        assert!(restored.iter().any(|c| c.layer == 0 && (c.start - 0.42).abs() < 0.03));
        assert_eq!(restored[0].layer_raw(), paint::layers_of(kind)[0].name);
        assert_eq!(restored[0].layer_name(false), paint::layers_of(kind)[0].zh);
        assert_eq!(restored[0].layer_name(true), paint::layers_of(kind)[0].en);
        // 序列帧特效（PVFX / 像素）走同样路径，组件名直接用特效名（不再叫「整张序列帧」）
        for key in ["pvfx:explosions/firework-burst", "pixel:fx/explosion-fire-32-a"] {
            let k = kind_of_key(key).unwrap_or_else(|| panic!("{key} 在库里"));
            let defs = paint::layers_of(k);
            assert_eq!(defs.len(), 1);
            let lib_e = &crate::vfx_lib::lib().effects[k - KIND_KEYS.len()];
            assert_eq!(defs[0].name, lib_e.name);
            assert!(!defs[0].name.contains("整张序列帧"));
            let mut s2 = VfxState::new();
            assert!(s2.select_by_key(key));
            s2.split_all_layers_for_test();
            assert_eq!(s2.selected, k);
            assert_eq!(s2.clips.len(), 1);
            assert_eq!(s2.clips[0].params.kind, k);
            assert_eq!(s2.clips[0].layer_raw(), lib_e.name);
            assert_eq!(s2.clips[0].layer_name(false), lib_e.zh);
            assert_eq!(s2.clips[0].layer_name(true), lib_e.en);
        }
        // 像素（source==3）保持原尺寸，序列帧（source==2）生成层定义仍非空、时长合法
        let mut saw_sheet = false;
        for (i, e) in crate::vfx_lib::lib().effects.iter().enumerate() {
            if e.source == 2 && e.sheet.is_some() {
                saw_sheet = true;
                assert!((0.2..=6.0).contains(&e.sheet.unwrap().world));
                assert!(paint::layers_of(KIND_KEYS.len() + i).len() == 1);
            }
        }
        assert!(saw_sheet, "库里应有序列帧特效");
    }

    #[test]
    fn s42_hero_time_uses_library_peak_and_card_labels_fit() {
        let st = VfxState::new();
        let k = kind_of_key("effekseer:Pierre02_130/FireBall").unwrap();
        let ext = &crate::vfx_lib::lib().effects[k - KIND_KEYS.len()];
        assert!((st.hero_time_of(k) - ext.hero).abs() < 1e-4, "外部特效高光取库里的峰值时刻");
        // 原生 8 套高光时刻保持手调值
        assert!((st.hero_time_of(0) - 0.55).abs() < 1e-6);
        assert!((st.hero_time_of(5) - 0.90).abs() < 1e-6);
        // 单行名称截断：短名原样，超长名保留前 N-1 字符 + 省略号，绝不超长
        assert_eq!(fit_card_label("Lines", 16), "Lines");
        assert_eq!(fit_card_label("Broken wire sparks", 16), "Broken wire spa…");
        assert_eq!(fit_card_label("一二三四五六七八九十十一十二十三十四十五十六", 16).chars().count(), 16);
        assert_eq!(fit_card_label("exactly-16-chars", 16), "exactly-16-chars");
        assert_eq!(fit_card_label("exactly-17-chars!", 16), "exactly-17-char…");
        assert_eq!(fit_card_label("anything", 0), "anything");
        // 未选中的引擎特效卡片高光落在爆发段：能量 / 粒子活跃度不为零
        let sala = kind_of_key("effekseer:MAGICALxSPIRAL/A_Salamander1").unwrap();
        let h = st.hero_time_of(sala);
        assert!((0.18..0.55).contains(&h), "Salamander hero={h}");
    }

    #[test]
    fn s43_search_tokens_source_words_and_component_match() {
        let st = VfxState::new();
        let toks = search_tokens("  引擎  Fire ");
        assert_eq!(toks.len(), 2);
        assert!(matches!(&toks[0], SearchToken::Plain(s) if s == "引擎"));
        assert!(matches!(&toks[1], SearchToken::Plain(s) if s == "fire"));
        assert!(search_tokens("   ").is_empty());
        let fireball = st
            .effects
            .iter()
            .find(|e| e.key == "effekseer:Pierre02_130/FireBall")
            .expect("FireBall 在目录里");
        let px = st.effects.iter().find(|e| e.source == 3).expect("有像素特效");
        let native = &st.effects[0];
        // 单词
        assert!(effect_matches_tokens(fireball, &search_tokens("fire")));
        assert!(effect_matches_tokens(fireball, &search_tokens("effekseer")));
        assert!(effect_matches_tokens(fireball, &[]));
        // 多词 AND：来源词 + 名字
        assert!(effect_matches_tokens(fireball, &search_tokens("引擎 fire")));
        assert!(effect_matches_tokens(fireball, &search_tokens("engine FIREBALL")));
        assert!(!effect_matches_tokens(fireball, &search_tokens("像素 fire")));
        assert!(effect_matches_tokens(px, &search_tokens("像素")));
        assert!(effect_matches_tokens(native, &search_tokens("原生")));
        // 组件：组件名 / 所属特效名 / 特效 key / 来源词，同样全部命中才算
        let glow_engine = search_tokens("引擎 glow");
        assert!(comp_matches_tokens(
            "Glow",
            "some effect",
            "effekseer:aaa/bbb",
            1,
            &glow_engine
        ));
        assert!(!comp_matches_tokens(
            "Glow",
            "some effect",
            "effekseer:aaa/bbb",
            2,
            &glow_engine
        ));
        assert!(comp_matches_tokens(
            "Line1",
            "FireBall",
            "effekseer:pierre02_130/fireball",
            1,
            &search_tokens("fireball")
        ));
        assert!(!comp_matches_tokens(
            "Line1",
            "FireBall",
            "effekseer:pierre02_130/fireball",
            1,
            &search_tokens("fireball water")
        ));
        assert!(comp_matches_tokens("Anything", "x", "y", 2, &[]));
    }

    // ── 第 48 轮：预览播放必须持续预约重绘（之前没人请求下一帧 → 鼠标一停就冻帧）──
    #[test]
    fn s48_playing_vfx_requests_repaint_every_frame_and_pause_stops() {
        let ctx = egui::Context::default();
        // 空跑两帧让 egui 初始化稳定（首帧本身会预约一次「补一帧」）
        let _ = ctx.run(Default::default(), |_| {});
        let _ = ctx.run(Default::default(), |_| {});
        assert!(!ctx.has_requested_repaint(), "空帧稳定后不该请求重绘");
        // 播放中：进帧时没人预约；调一次后这一帧就挂上了下一帧的重绘请求
        let mut seq: Vec<bool> = Vec::new();
        let _ = ctx.run(Default::default(), |c| {
            seq.push(c.has_requested_repaint()); // 调之前：false
            vfx_repaint_if_playing(c, true);
            seq.push(c.has_requested_repaint()); // 调之后：true
        });
        assert_eq!(
            seq,
            vec![false, true],
            "播放中必须请求重绘，否则鼠标一停预览就冻住"
        );
        // 连续第二帧播放中：egui 会把上一帧的预约结算成这一帧，调完仍要继续挂下一帧，
        // 不然只走两帧又停（egui 的预约只对下一帧有效）
        let mut second = false;
        let _ = ctx.run(Default::default(), |c| {
            vfx_repaint_if_playing(c, true);
            second = c.has_requested_repaint();
        });
        assert!(second, "第二帧仍要预约，否则只走两帧又停");
        // 空走一帧把上一帧的预约结算掉
        let _ = ctx.run(Default::default(), |_| {});
        // 暂停：帧内调用后没有任何重绘请求，帧外也不该再挂着
        let mut paused_in = true;
        let _ = ctx.run(Default::default(), |c| {
            paused_in = c.has_requested_repaint(); // 进帧时：false
            vfx_repaint_if_playing(c, false);
            paused_in |= c.has_requested_repaint();
        });
        assert!(!paused_in, "暂停后不该再请求重绘");
        assert!(!ctx.has_requested_repaint(), "暂停后不该空转");
    }

    #[test]
    fn s48_tick_advances_while_playing_loops_and_still_wants_repaint() {
        let theme = ui_kit::theme::Theme::load_variant(ui_kit::theme::Variant::Default);
        let mut app = crate::app::EditorApp::new(theme);
        app.workspace = crate::app::Workspace::Vfx;
        app.vfx.playing = true;
        app.vfx.time = 0.0;
        app.vfx.speed = 1.0;
        app.vfx.reverse_play = false;
        app.vfx.looping = true;
        for _ in 0..10 {
            app.vfx.tick(1.0 / 60.0);
        }
        assert!(
            (app.vfx.time - 10.0 / 60.0).abs() < 1e-3,
            "播放 10 帧时间应前进到 0.167 s，实际 {}",
            app.vfx.time
        );
        // 循环区间整圈之后 playing 仍为 true → 还得继续预约重绘
        let dur = app.vfx.timeline_duration();
        app.vfx.time = dur - 0.05;
        app.vfx.tick(0.2);
        assert!(app.vfx.playing, "循环播放不应停下");
        assert!(app.vfx.time <= dur + 1e-3 && app.vfx.time >= 0.0, "time {}", app.vfx.time);
        assert!(app.vfx.time < dur - 0.1, "应已绕回开头，实际 {}", app.vfx.time);
        // 不循环：播到末尾自己停下，之后不再需要重绘
        app.vfx.looping = false;
        app.vfx.time = dur - 0.01;
        app.vfx.tick(0.1);
        assert!(!app.vfx.playing, "不循环播到末尾应自动暂停");
        assert!((app.vfx.time - dur).abs() < 1e-3);
    }

    #[test]
    fn s49_bilingual_names_switch_search_and_old_projects() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        assert!(!st.name_en, "默认必须是中文");
        let is_han = |c: char| ('\u{4e00}'..='\u{9fff}').contains(&c);
        let is_kana = |c: char| ('\u{3040}'..='\u{30ff}').contains(&c);
        for e in &st.effects {
            let zh = e.display_name(false);
            let en = e.display_name(true);
            assert!(zh.chars().any(is_han), "{} 中文名无汉字: {}", e.key, zh);
            assert!(!zh.chars().any(|c| c.is_ascii_alphanumeric()), "{} 中文名含英文/数字: {}", e.key, zh);
            assert!(!en.chars().any(|c| is_han(c) || is_kana(c)), "{} 英文名含中日文: {}", e.key, en);
        }
        for kind in 0..st.effects.len() {
            for d in paint::layers_of(kind) {
                assert!(d.zh.chars().any(is_han), "层中文名无汉字: {}", d.zh);
                assert!(!d.zh.chars().any(|c| c.is_ascii_alphanumeric()), "层中文名含英文/数字: {}", d.zh);
                assert!(!d.en.chars().any(|c| is_han(c) || is_kana(c)), "层英文名含中日文: {}", d.en);
                assert_eq!(d.display(false), d.zh);
                assert_eq!(d.display(true), d.en);
            }
        }
        // 原生套 + 组件：中 / 英切换
        assert_eq!(st.effects[0].display_name(false), "火焰");
        assert_eq!(st.effects[0].display_name(true), "Flame");
        assert_eq!(paint::layers_of(0)[0].display(false), "烟柱");
        assert_eq!(paint::layers_of(0)[0].display(true), "Smoke Column");
        st.playing = false;
        assert_eq!(st.clips[0].layer_name(false), "烟柱");
        assert_eq!(st.clips[0].layer_name(true), "Smoke Column");
        assert_eq!(st.clips[0].layer_raw(), "烟柱");
        // 引擎特效：组件名按语言切换，但 kind / layer / 规范原名不变
        let ek = kind_of_key("effekseer:Pierre02_130/FireBall").unwrap();
        let mut s2 = VfxState::new();
        assert!(s2.select_by_key("effekseer:Pierre02_130/FireBall"));
        s2.split_all_layers_for_test();
        let l0 = &s2.clips[0];
        assert_eq!(l0.layer_name(false), "风");
        assert_eq!(l0.layer_name(true), "Wind");
        assert_eq!(l0.layer_raw(), "Wind");
        // 搜索：中文名 / 英文名都能命中（不需要切语言才能搜到）
        let e = &st.effects[ek];
        assert!(effect_matches_tokens(e, &search_tokens("火球")));
        assert!(effect_matches_tokens(e, &search_tokens("fire ball")));
        assert!(effect_matches_tokens(e, &search_tokens("fireball")));
        // 存档：写规范原名；读档接受 规范原名 / 中文名 / 英文名 三种（旧档 + 双语档都读得回）
        let mut s3 = VfxState::new();
        assert!(s3.select_by_key("effekseer:Pierre01_130/Flame"));
        s3.split_all_layers_for_test();
        let raw_docs = s3.clip_docs();
        assert!(raw_docs.iter().any(|d| d.layer == "Halo"), "存档应写规范原名");
        let flk = kind_of_key("effekseer:Pierre01_130/Flame").unwrap();
        let fl_layers = paint::layers_of(flk);
        let fv_idx = fl_layers
            .iter()
            .position(|d| d.name == "FireVariation 5")
            .expect("Flame 有 FireVariation 5 层");
        let fv = &fl_layers[fv_idx];
        assert_eq!((fv.zh, fv.en), ("火焰变体·五", "Fire Variation 5"));
        assert!(fv.name != fv.zh && fv.name != fv.en, "该层三种名字都不同，才能测出兼容");
        let base_doc = raw_docs
            .iter()
            .find(|d| d.layer == fv.name)
            .expect("FireVariation 5 在时间线里")
            .clone();
        for nm in [fv.name, fv.zh, fv.en] {
            let mut one = base_doc.clone();
            one.layer = nm.to_string();
            let mut q = VfxState::new();
            q.clips_from_docs(&[one]);
            assert_eq!(q.clips.len(), 1, "层名 {nm} 应能读回");
            let back = &q.clips[0];
            assert_eq!(back.kind, flk);
            assert_eq!(back.layer, fv_idx, "FireVariation 5 的层下标应还原");
            assert_eq!(back.layer_raw(), fv.name);
            assert_eq!(back.layer_name(false), "火焰变体·五");
            assert_eq!(back.layer_name(true), "Fire Variation 5");
        }
    }

    #[test]
    fn s50_search_pinyin_initials_and_slash_regex() {
        let mut st = VfxState::new();
        let fire = &st.effects[0];
        assert_eq!((fire.zh, fire.en), ("火焰", "Flame"));
        // 拼音全拼 / 前缀 / 首字母
        assert!(effect_matches_tokens(fire, &search_tokens("huoyan")));
        assert!(effect_matches_tokens(fire, &search_tokens("huo")));
        assert!(effect_matches_tokens(fire, &search_tokens("HY")));
        assert!(!effect_matches_tokens(fire, &search_tokens("dianhuo")));
        // 正斜杠正则：大小写不敏感、可锚定、可与普通词混用（AND）
        assert!(effect_matches_tokens(fire, &search_tokens("/FLAME/")));
        assert!(effect_matches_tokens(fire, &search_tokens("/^flam.$/")));
        assert!(effect_matches_tokens(fire, &search_tokens("/^火.*焰$/")));
        assert!(effect_matches_tokens(fire, &search_tokens("原生 /^flam.$/")));
        assert!(!effect_matches_tokens(fire, &search_tokens("/^焰/")));
        assert!(!effect_matches_tokens(fire, &search_tokens("像素 /^flam.$/")));
        // 写坏的 /.../ 不崩，退回普通子串匹配
        let bad = search_tokens("/[/");
        assert!(matches!(&bad[0], SearchToken::Plain(s) if s == "/[/"));
        assert!(!effect_matches_tokens(fire, &bad));
        // 组件：组件名、所属特效名的拼音与首字母都参与匹配
        let ek = kind_of_key("effekseer:Pierre02_130/FireBall").unwrap();
        let layers = paint::layers_of(ek);
        let d = layers
            .iter()
            .find(|d| crate::vfx_pinyin::lookup(d.zh).0.len() >= 4)
            .expect("FireBall 有至少两个汉字的中文组件名");
        let (py, pyi) = crate::vfx_pinyin::lookup(&d.zh);
        let cname_all = format!("{} {} {}{}", d.name, d.zh, d.en, pinyin_suffix(&d.zh));
        let (epy, epyi) = crate::vfx_pinyin::lookup(&st.effects[ek].zh);
        let ename_lc = format!(
            "{} {} {}{}",
            st.effects[ek].name,
            st.effects[ek].zh,
            st.effects[ek].en,
            pinyin_suffix(&st.effects[ek].zh)
        )
        .to_lowercase();
        let ekey_lc = st.effects[ek].key.to_lowercase();
        let src = st.effects[ek].source;
        assert!(comp_matches_tokens(&cname_all, &ename_lc, &ekey_lc, src, &search_tokens(py)));
        assert!(comp_matches_tokens(&cname_all, &ename_lc, &ekey_lc, src, &search_tokens(pyi)));
        if !epy.is_empty() {
            assert!(comp_matches_tokens(&cname_all, &ename_lc, &ekey_lc, src, &search_tokens(&epy[..2])));
        }
        assert!(comp_matches_tokens(&cname_all, &ename_lc, &ekey_lc, src, &search_tokens("/fire|wind/")));
        assert!(!comp_matches_tokens(&cname_all, &ename_lc, &ekey_lc, src, &search_tokens("zzzz")));
        let _ = (&epy, &epyi);
        // select_by_query（命令面板 / 快捷跳转）同样支持拼音与正则
        assert!(st.select_by_query("huoyan"));
        assert_eq!(st.selected, 0);
        assert!(st.select_by_query("/^雷/"));
        assert_eq!(st.selected, 1);
        assert!(!st.select_by_query(""));
        assert!(!st.select_by_query("绝不存在的特效zz"));
    }

    #[test]
    fn s53_floor_fx_defaults_write_undo_and_docs_roundtrip() {
        // 1) 默认值：火焰关；雷电 / 爆炸 / 暗影冲击默认「光波 + 地裂」，魔法阵 / 治疗默认「光波」
        let mut st = VfxState::new();
        assert_eq!(st.preview_params().floor_fx, 0);
        assert_eq!(st.preview_params().floor_radius, paint::DEFAULT_FLOOR_RADIUS);
        assert_eq!(st.preview_params().floor_power, 1.0);
        st.select_by_key("lightning.effect");
        assert_eq!(st.selected, 1);
        let p = st.preview_params();
        assert_eq!(p.floor_fx, 3);
        assert!((p.floor_radius - 2.4).abs() < 1e-6);
        assert!((p.floor_power - 1.0).abs() < 1e-6);
        assert!(st.clips.iter().all(|c| c.params.floor_fx == 3));
        st.select_by_key("magic_circle.effect");
        assert_eq!(st.preview_params().floor_fx, 1);
        st.select_by_key("explosion.effect");
        assert_eq!(st.preview_params().floor_fx, 3);
        st.select_by_key("shadow_burst.effect");
        assert_eq!(st.preview_params().floor_fx, 3);
        st.select_by_key("heal_aura.effect");
        assert_eq!(st.preview_params().floor_fx, 1);
        // 外部特效大多默认关，不擅自改 1000+ 套的观感
        st.select(8);
        assert_eq!(st.preview_params().floor_fx, 0);
        // 名字明确是「地面 / 地裂 / 坑洞 / 砸地」的外部特效自动带地面互动
        for (part, want) in [
            ("crater-impact", 3u8),
            ("ground-crack-warn", 3),
            ("fissure", 3),
            ("ground-flames", 1),
            ("consecrated-ground", 1),
            ("whip-crack", 0),
            ("Pierre01_130/Background", 0),
        ] {
            let idx = st
                .effects
                .iter()
                .position(|e| e.kind >= KIND_KEYS.len() && e.key.contains(part))
                .unwrap_or_else(|| panic!("找不到特效 {part}"));
            st.select(idx);
            assert_eq!(st.preview_params().floor_fx, want, "特效 {part} 默认地面动效不对");
        }

        // 2) 选中组件：只改这一段；撤销 / 重做跟着片段走
        st.select_by_key("lightning.effect");
        st.selected_clip = Some(0);
        let p0 = st.clips[0].params;
        st.load_sliders_from(&p0);
        st.floor_fx = 2;
        st.floor_delay = 0.35;
        st.floor_radius = 3.5;
        st.floor_power = 1.6;
        st.write_sliders_to_clips();
        assert_eq!(st.undo_label(), Some("调参数"));
        let c0 = &st.clips[0].params;
        assert_eq!(c0.floor_fx, 2);
        assert!((c0.floor_delay - 0.35).abs() < 1e-6);
        assert!((c0.floor_radius - 3.5).abs() < 1e-6);
        assert!((c0.floor_power - 1.6).abs() < 1e-6);
        assert!(st.clips[1..].iter().all(|c| c.params.floor_fx == 3), "别的组件应保持原样");
        st.undo();
        assert_eq!(st.clips[0].params.floor_fx, 3);
        assert!((st.clips[0].params.floor_radius - 2.4).abs() < 1e-6);
        st.redo();
        assert_eq!(st.clips[0].params.floor_fx, 2);
        assert!((st.clips[0].params.floor_radius - 3.5).abs() < 1e-6);

        // 3) 未选中：整套本特效全部组件一起改
        st.clear_selection();
        st.loaded_clip = None;
        st.floor_fx = 1;
        st.floor_delay = 0.2;
        st.floor_radius = 4.0;
        st.floor_power = 1.2;
        st.write_sliders_to_clips();
        assert!(st
            .clips
            .iter()
            .filter(|c| c.kind == 1)
            .all(|c| c.params.floor_fx == 1
                && (c.params.floor_delay - 0.2).abs() < 1e-6
                && (c.params.floor_radius - 4.0).abs() < 1e-6
                && (c.params.floor_power - 1.2).abs() < 1e-6));

        // 4) 落盘往返；非法值夹回合法范围
        let docs = st.clip_docs();
        let src = st
            .clips
            .iter()
            .find(|c| c.params.floor_fx == 1)
            .cloned()
            .unwrap();
        let d0 = docs
            .iter()
            .find(|d| d.kind == "lightning.effect" && d.layer == src.layer_raw())
            .unwrap();
        assert_eq!(d0.params.floor_fx, 1);
        assert!((d0.params.floor_delay - 0.2).abs() < 1e-6);
        assert!((d0.params.floor_radius - 4.0).abs() < 1e-6);
        assert!((d0.params.floor_power - 1.2).abs() < 1e-6);
        let mut back = VfxState::new();
        back.clips_from_docs(&docs);
        let rb = back
            .clips
            .iter()
            .find(|c| c.kind == 1 && c.layer == src.layer)
            .unwrap();
        assert_eq!(rb.params.floor_fx, 1);
        assert!((rb.params.floor_delay - 0.2).abs() < 1e-6);
        assert!((rb.params.floor_radius - 4.0).abs() < 1e-6);
        assert!((rb.params.floor_power - 1.2).abs() < 1e-6);
        let mut wild = docs.clone();
        wild[0].params.floor_fx = 255;
        wild[0].params.floor_delay = 99.0;
        wild[0].params.floor_radius = 0.01;
        wild[0].params.floor_power = 50.0;
        back.clips_from_docs(&wild);
        let w = &back.clips[0].params;
        assert_eq!(w.floor_fx, 3);
        assert_eq!(w.floor_delay, 3.0);
        assert_eq!(w.floor_radius, 0.6);
        assert_eq!(w.floor_power, 2.0);
        // 老工程（VfxParamsDoc 默认）：地面动效关
        let old = editor_core::project::VfxParamsDoc::default();
        assert_eq!(old.floor_fx, 0);
        assert_eq!(old.floor_radius, paint::DEFAULT_FLOOR_RADIUS);

        // 5) 重置参数回到当前特效默认
        st.floor_radius = 5.5;
        st.floor_fx = 0;
        st.reset_params();
        assert_eq!(st.floor_fx, 3);
        assert!((st.floor_radius - 2.4).abs() < 1e-6);
    }

    #[test]
    fn s54_floor_tint_defaults_roundtrip_and_marker_math() {
        // 1) 原生特效地面色 = 自动跟随主色（[0,0,0]）；外部地面特效默认取贴图主色（不再白）
        let mut st = VfxState::new();
        st.select_by_key("lightning.effect");
        assert_eq!(st.preview_params().floor_tint, [0, 0, 0]);
        assert_eq!(st.preview_params().floor_color(), st.preview_params().graded());
        let flame_i = st
            .effects
            .iter()
            .position(|e| e.key.contains("ground-flames") && !e.key.contains("__"))
            .unwrap();
        st.select(flame_i);
        let p = st.preview_params();
        assert_eq!(p.floor_fx, 1);
        assert_ne!(p.floor_tint, [0, 0, 0], "地面火焰应带贴图主色");
        assert_ne!(p.floor_color(), [255, 255, 255], "地面光波不该是中性白");
        assert!(st.clips[0].params.floor_color() != [255, 255, 255]);
        let fissure_i = st
            .effects
            .iter()
            .position(|e| e.key.contains("nature/fissure"))
            .unwrap();
        st.select(fissure_i);
        let pf = st.preview_params();
        assert_eq!(pf.floor_fx, 3);
        let fc = pf.floor_color();
        assert!(fc[0] > fc[2] + 40, "裂隙地面应偏暖色 fc={fc:?}");
        // 选中另一个外部特效（默认地面动效关）不残留上一套地面色
        let other_i = st
            .effects
            .iter()
            .position(|e| e.kind >= KIND_KEYS.len() && e.key.contains("candle-flame"))
            .unwrap();
        st.select(other_i);
        assert_eq!(st.preview_params().floor_fx, 0);

        // 2) 落盘往返保留地面色；老工程（floor_tint 缺省 0）打开外部特效自动补主色
        st.select(fissure_i);
        let tint = st.preview_params().floor_tint;
        assert_ne!(tint, [0, 0, 0]);
        let docs = st.clip_docs();
        let mut back = VfxState::new();
        back.clips_from_docs(&docs);
        assert!(back.clips.iter().all(|c| c.params.floor_tint == tint));
        let mut old_docs = docs.clone();
        for d in &mut old_docs {
            d.params.floor_tint = [0, 0, 0];
        }
        back.clips_from_docs(&old_docs);
        assert!(back.clips.iter().all(|c| c.params.floor_tint == tint), "老工程应自动补贴图主色");
        // 原生老工程仍保持自动跟随
        st.select_by_key("lightning.effect");
        let mut nd = st.clip_docs();
        nd[0].params.floor_tint = [0, 0, 0];
        back.clips_from_docs(&nd);
        assert_eq!(back.clips[0].params.floor_tint, [0, 0, 0]);

        // 3) 时间线标记反解：1× 线性 / 2× 加速 / 曲线 / 倒放 / 延迟超出片段范围
        let mut c = st.clips[0].clone();
        c.dur = 2.0;
        c.speed = 1.0;
        c.curve = 0;
        c.reverse = false;
        c.offset = 0.0;
        c.params.floor_fx = 1;
        c.params.floor_delay = 0.5;
        assert!((floor_marker_local(&c) - 0.5).abs() < 1e-3);
        assert!((floor_delay_at_local(&c, 0.5) - 0.5).abs() < 1e-6);
        c.speed = 2.0;
        c.params.floor_delay = 1.0;
        assert!((floor_marker_local(&c) - 0.5).abs() < 1e-3, "2× 时 1s 延迟应落在片段 0.5s 处");
        assert!((floor_delay_at_local(&c, 0.5) - 1.0).abs() < 1e-6);
        c.speed = 1.0;
        c.curve = 2;
        c.params.floor_delay = 0.6;
        let lit = floor_marker_local(&c);
        assert!((floor_delay_at_local(&c, lit) - 0.6).abs() < 0.011);
        c.curve = 0;
        c.dur = 1.0;
        c.reverse = true;
        c.params.floor_delay = 0.25;
        assert!((floor_marker_local(&c) - 0.75).abs() < 1e-3, "倒放时延迟 0.25s 落在 0.75s 处");
        assert!((floor_delay_at_local(&c, 0.75) - 0.25).abs() < 1e-6);
        // 延迟 3s 但片段只有 1s：标记钉在末端，拖到末端换算回可达到的 1s
        c.reverse = false;
        c.params.floor_delay = 3.0;
        assert!((floor_marker_local(&c) - 1.0).abs() < 1e-3);
        assert!((floor_delay_at_local(&c, 1.0) - 1.0).abs() < 1e-6);
        // 拖动不改非地面参数，并保留两位小数
        c.params.floor_delay = 0.0;
        c.params.floor_fx = 0;
        assert!((floor_marker_local(&c) - 0.0).abs() < 1e-6);
        c.params.floor_fx = 1;
        assert!((floor_delay_at_local(&c, 0.337) - 0.34).abs() < 1e-6);
    }

    #[test]
    fn s55_split_clip_at_clicked_time_moves_playhead_and_undoes_once() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        let n0 = st.clips.len();
        assert!(!st.blade, "刀片模式默认关");
        st.time = 0.0;
        let orig = st.clips[3].clone();
        let msg = st.split_clip_at(3, 0.40).unwrap();
        assert!(msg.contains("0.40"), "{msg}");
        assert_eq!(st.clips.len(), n0 + 1);
        let ri = st.clips.len() - 1;
        assert_eq!(st.selected_clip, Some(ri));
        assert_eq!(st.selected_clips, vec![ri]);
        assert!((st.time - 0.40).abs() < 1e-5, "播放头应落到切口");
        assert!((st.clips[3].dur - 0.40).abs() < 1e-5);
        assert!((st.clips[ri].start - 0.40).abs() < 1e-5);
        assert!((st.clips[ri].offset - 0.40).abs() < 1e-4, "右段偏移接上");
        assert!((st.clips[ri].dur - (orig.dur - 0.40)).abs() < 1e-4);
        // 离两端太近 / 锁定：拒绝
        assert!(st.split_clip_at(3, 0.01).is_err());
        assert!(st.split_clip_at(3, 89.0).is_err());
        st.clips[3].locked = true;
        assert!(st.split_clip_at(3, 0.70).unwrap_err().contains("锁定"));
        st.clips[3].locked = false;
        // 一步撤销回到切前
        assert_eq!(st.undo_len(), 1);
        let _ = st.undo();
        assert_eq!(st.clips.len(), n0);
    }

    #[test]
    fn s55_split_all_at_playhead_cuts_every_layer_in_one_undo() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.time = 0.60;
        let n0 = st.clips.len();
        assert!(n0 >= 2);
        let msg = st.split_all_at_playhead().unwrap();
        assert!(msg.contains(&n0.to_string()), "应报告切开的段数：{msg}");
        assert_eq!(st.clips.len(), n0 * 2);
        assert!(st.selected_clip.is_none(), "全切后清空选中，方便逐段点选");
        for l in 0..paint::layers_of(0).len() {
            let segs: Vec<_> = st.clips.iter().filter(|c| c.kind == 0 && c.layer == l).collect();
            assert_eq!(segs.len(), 2, "层 {l} 应切成两段");
            let (a, b) = (segs[0], segs[1]);
            assert!((a.start + a.dur - b.start).abs() < 1e-4, "左右段无缝隙");
            assert!((b.start - 0.60).abs() < 1e-3, "右段从切口开始");
            assert!((a.dur - 0.60).abs() < 1e-3);
            assert!((b.offset - 0.60).abs() < 1e-4, "右段时间偏移连续");
        }
        assert_eq!(st.undo_len(), 1, "一刀全切只记一步撤销");
        let _ = st.undo();
        assert_eq!(st.clips.len(), n0);
        // 播放头在片段外：拒绝、不加片段、不记撤销
        st.time = 9.0;
        assert!(st.split_all_at_playhead().is_err());
        assert_eq!(st.clips.len(), n0);
        assert_eq!(st.undo_len(), 0);
    }

    #[test]
    fn s55_select_layer_and_smart_split_handle_playhead_position() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.time = 0.0;
        let msg = st.select_layer(0, 2).unwrap();
        assert!(msg.contains("已选中组件") && msg.contains("按 S"), "{msg}");
        let sel = st.selected_clip.unwrap();
        assert_eq!(st.clips[sel].layer, 2);
        let c = st.clips[sel].clone();
        assert!(
            st.time > c.start + 0.05 && st.time < c.end() - 0.05,
            "选层后播放头应落进片段里 t={}",
            st.time
        );
        let before = st.clips.len();
        st.split_selected().unwrap();
        assert_eq!(st.clips.len(), before + 1);
        // 再点同一层：优先选播放头落在其内部的那一段（切口在边界，选回第一段并再次挪播放头）
        let msg2 = st.select_layer(0, 2).unwrap();
        assert!(msg2.contains("已选中组件"), "{msg2}");
        assert_eq!(st.selected_clip.unwrap(), sel);

        // 没选片段时按 S：播放头下只有 1 段 → 直接切它
        let mut only = VfxState::new();
        only.clear_timeline();
        only.time = 0.0;
        let i = only.add_component(5, 0, 0.0);
        let layer = only.clips[i].layer;
        only.clear_selection();
        only.time = 0.63;
        let msg3 = only.split_smart().unwrap();
        assert!(msg3.contains("分割"), "{msg3}");
        assert_eq!(only.clips.len(), 2);
        assert!(only.clips.iter().filter(|c| c.layer == layer).count() == 2);
        assert!(only.selected_clip.is_some());

        // 多段重叠又没选中：不瞎切，提示先选一段 / 刀片 / Shift+S
        let mut many = VfxState::new();
        many.split_all_layers_for_test();
        many.clear_selection();
        many.time = 0.50;
        let err = many.split_smart().unwrap_err();
        assert!(err.contains("Shift+S") && err.contains("刀片"), "{err}");
        assert_eq!(many.clips.len(), paint::layers_of(0).len());
    }

    #[test]
    fn s55_clip_menu_offers_split_at_click_time_and_split_all() {
        let mut st = VfxState::new();
        st.split_all_layers_for_test();
        st.time = 0.50;
        let c = st.clips[0].clone();
        let items = st.clip_menu_items_at(0, Some(0.40));
        let labels: Vec<&str> = items.iter().map(|it| it.label.as_str()).collect();
        let at = labels
            .iter()
            .position(|l| l.contains("在此处切开") && l.contains("0.40"))
            .expect("右键菜单应有在此处切开");
        let playhead = labels
            .iter()
            .position(|l| l.contains("在播放头分割"))
            .expect("应保留在播放头分割");
        let all = labels
            .iter()
            .position(|l| l.contains("一刀切开全部"))
            .expect("多段重叠时应有一刀切开全部");
        assert!(at < playhead && playhead < all, "菜单顺序不对：{labels:?}");
        assert!(items.iter().any(|it| it.key == "Shift+S"));
        match items[at].exec {
            crate::cmd::Exec::VfxClipSplitAt(idx, t) => {
                assert_eq!(idx, 0);
                assert!((t - 0.40).abs() < 1e-4);
            }
            _ => panic!("在此处切开应执行 VfxClipSplitAt"),
        }
        // 靠近边缘不提供「在此处切开」（避免切出 0 长度的碎片）
        let edge = st.clip_menu_items_at(0, Some(c.start + 0.01));
        assert!(!edge.iter().any(|it| it.label.contains("在此处切开")));
        // 不传点击时间：与旧菜单一致，不出现该入口
        let plain = st.clip_menu_items(0);
        assert!(!plain.iter().any(|it| it.label.contains("在此处切开")));
    }

    #[test]
    fn s58_right_panel_sections_default_folded() {
        // 第 58 轮：右栏卡片默认折叠。基本页只展开「颜色」；
        // 循环区间、地面动效、位置与大小、时间类卡片默认收起；高级页四块默认展开。
        let st = VfxState::new();
        assert!(st.basic, "默认停在基本页");
        assert!(!st.sec_open[0], "循环区间默认收起");
        assert!(st.sec_open[1], "颜色默认展开");
        assert!(!st.sec_open[2], "地面动效默认收起");
        assert!(!st.sec_open[3], "位置与大小默认收起");
        assert!(st.sec_open[4..8].iter().all(|&b| !b), "时间类卡片默认收起");
        assert!(st.sec_open[8..12].iter().all(|&b| b), "高级页四块默认展开");
    }

    #[test]
    fn s60_lib_sort_default_name_and_source() {
        // 第 60 轮：左栏排序（网格 / 列表共用）。
        let mut st = VfxState::new();
        assert_eq!(st.lib_sort, 0);
        let mut idx: Vec<usize> = (0..st.effects.len()).collect();
        let mut empty = Vec::new();
        // 默认顺序：保持库内原顺序（不重排）
        st.apply_lib_sort(&mut idx, &mut empty);
        assert!(idx.windows(2).all(|w| w[0] < w[1]));

        // 按来源：source 单调不减
        st.lib_sort = 2;
        st.apply_lib_sort(&mut idx, &mut empty);
        assert!(idx
            .windows(2)
            .all(|w| st.effects[w[0]].source <= st.effects[w[1]].source));
        assert!(st.effects[idx[0]].source == 0, "原生特效应排在最前");

        // 按名称（中文：拼音升序；不是按库内序号）
        st.lib_sort = 1;
        st.name_en = false;
        st.apply_lib_sort(&mut idx, &mut empty);
        let keys: Vec<String> = idx
            .iter()
            .map(|&i| lib_sort_name_key(st.effects[i].zh, st.effects[i].en, false))
            .collect();
        assert!(keys.windows(2).all(|w| w[0] <= w[1]));
        // 「爆炸」(bao) 应排在「火焰」(huo) 前面
        let pos_bao = idx
            .iter()
            .position(|&i| st.effects[i].zh == "爆炸")
            .expect("库内应有「爆炸」");
        let pos_huo = idx
            .iter()
            .position(|&i| st.effects[i].zh == "火焰")
            .expect("库内应有「火焰」");
        assert!(pos_bao < pos_huo, "中文按拼音排序：爆炸应排在火焰前");

        // 按名称（English：全小写英文升序）
        st.name_en = true;
        st.apply_lib_sort(&mut idx, &mut empty);
        let keys_en: Vec<String> = idx
            .iter()
            .map(|&i| lib_sort_name_key(st.effects[i].zh, st.effects[i].en, true))
            .collect();
        assert!(keys_en.windows(2).all(|w| w[0] <= w[1]));
        assert!(
            keys_en
                .iter()
                .all(|k| !k.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))),
            "English 名排序键不应含汉字：{:?}",
            keys_en.iter().find(|k| k.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)))
        );

        // 组件：按来源 / 名称同样生效
        let mut comps: Vec<(usize, usize)> = Vec::new();
        let mut empty_idx: Vec<usize> = Vec::new();
        for k in 0..st.effects.len() {
            for l in 0..paint::layers_of(k).len() {
                comps.push((k, l));
            }
        }
        let total = comps.len();
        assert!(total > 1000);
        st.lib_sort = 2;
        st.name_en = false;
        st.apply_lib_sort(&mut empty_idx, &mut comps);
        assert_eq!(comps.len(), total);
        assert!(comps
            .windows(2)
            .all(|w| st.effects[w[0].0].source <= st.effects[w[1].0].source));
        st.lib_sort = 1;
        st.apply_lib_sort(&mut empty_idx, &mut comps);
        let ck: Vec<String> = comps
            .iter()
            .map(|&(k, l)| {
                let d = &paint::layers_of(k)[l];
                lib_sort_name_key(d.zh, d.en, false)
            })
            .collect();
        assert!(ck.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn s64_rot_clamps_roundtrips_and_gizmo_stays_inside_viewport() {
        use crate::vfx_render::clamp_rot;
        assert_eq!(clamp_rot(0.0), 0.0);
        assert_eq!(clamp_rot(360.0), 0.0);
        assert_eq!(clamp_rot(-360.0), 0.0);
        assert_eq!(clamp_rot(190.0), -170.0);
        assert_eq!(clamp_rot(-190.0), 170.0);
        assert_eq!(clamp_rot(f32::NAN), 0.0);
        assert_eq!(clamp_rot(f32::INFINITY), 0.0);

        // 旋转写回选中片段 → doc 往返保留 → 老工程（无 rot 字段）默认 0
        let mut st = VfxState::new();
        st.select(0);
        assert!(!st.clips.is_empty());
        st.selected_clip = Some(0);
        st.selected_clips = vec![0];
        st.rot = 37.5;
        st.scale = 1.25;
        st.ox = 0.4;
        st.write_sliders_to_clips();
        assert!((st.clips[0].params.rot - 37.5).abs() < 1e-4);
        let d = params_to_doc(&st.clips[0].params);
        assert!((d.rot - 37.5).abs() < 1e-4);
        let back = params_from_doc(&d, &st.clips[0].params, st.clips[0].kind);
        assert!((back.rot - 37.5).abs() < 1e-4);
        let old: editor_core::project::VfxParamsDoc = serde_json::from_str("{}").unwrap();
        assert_eq!(old.rot, 0.0);
        // 越界旋转载入滑块时自动归一
        let mut wild = st.clips[0].params;
        wild.rot = 720.0 + 15.0;
        st.load_sliders_from(&wild);
        assert!((st.rot - 15.0).abs() < 1e-4);

        // Gizmo：手柄不超出视口；右下角方块就是包围盒右下角；小层也保证可点大小
        let full = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(900.0, 600.0));
        let cam = st.cam;
        let shape = |rect: egui::Rect| crate::vfx_render::LayerShape {
            flat: false,
            external: false,
            cpt: egui::pos2(rect.center().x, rect.bottom()),
            top: egui::pos2(rect.center().x, rect.top()),
            rx: rect.width() * 0.5,
            ry: rect.height() * 0.05,
            rect,
        };
        let s0 = shape(egui::Rect::from_min_max(
            egui::pos2(380.0, 150.0),
            egui::pos2(520.0, 430.0),
        ));
        let g = stage_gizmo_for(full, &st.clips, &[(0, s0)], &[0], cam).expect("gizmo");
        assert!(full.contains(g.scale_pos));
        assert!(full.contains(g.rot_pos));
        assert_eq!(g.scale_pos, egui::pos2(g.rect.right(), g.rect.bottom()));
        // 整层都在视口外 / 没目标时不画
        assert!(stage_gizmo_for(full, &st.clips, &[(0, s0)], &[], cam).is_none());
        // 很小的层会被撑到最小可点尺寸（72×64）
        let tiny = shape(egui::Rect::from_min_max(
            egui::pos2(448.0, 298.0),
            egui::pos2(452.0, 302.0),
        ));
        let g2 = stage_gizmo_for(full, &st.clips, &[(0, tiny)], &[0], cam).expect("tiny gizmo");
        assert!(g2.rect.width() >= 71.9 && g2.rect.height() >= 63.9);
    }

    #[test]
    fn s67_content_crop_halves_material_restores_and_persists() {
        let mut st = VfxState::new();
        st.select(0);
        st.clear_selection();
        let kind = st.selected;
        let n_all = st.clips.iter().filter(|c| c.kind == kind).count();
        assert!(n_all > 0);
        assert!(!st.selected_content_cropped());
        // 没选中片段 → 动当前特效全部组件
        let msg = st.crop_selected_content(CropMode::KeepLeft).unwrap();
        assert!(msg.contains("只留左半"), "{msg}");
        for c in st.clips.iter().filter(|c| c.kind == kind) {
            assert_eq!(c.params.uv_crop, [0.0, 0.0, 0.5, 1.0]);
        }
        assert!(st.selected_content_cropped());
        // 再切右半 → 在左半基础上再对半 = [0.25, 0, 0.5, 1]
        st.crop_selected_content(CropMode::KeepRight).unwrap();
        for c in st.clips.iter().filter(|c| c.kind == kind) {
            assert_eq!(c.params.uv_crop, [0.25, 0.0, 0.5, 1.0]);
        }
        // 标签必须反映已切成四分之一，而不是还写「左半」
        assert_eq!(VfxState::crop_label([0.5, 0.0, 1.0, 1.0]), "右半");
        assert_eq!(VfxState::crop_label([0.0, 0.0, 0.5, 1.0]), "左半");
        assert_eq!(VfxState::crop_label([0.25, 0.0, 0.5, 1.0]), "左25–50%");
        assert_eq!(VfxState::crop_label([0.0, 0.5, 1.0, 1.0]), "下半");
        assert_eq!(VfxState::crop_label([0.0, 0.0, 0.5, 0.5]), "左半·上半");
        // 还原整张
        let msg = st.restore_selected_content().unwrap();
        assert!(msg.contains("还原"), "{msg}");
        assert!(!st.selected_content_cropped());
        for c in st.clips.iter().filter(|c| c.kind == kind) {
            assert_eq!(c.params.uv_crop, crate::vfx_render::UV_CROP_FULL);
        }
        // 撤销能退回上一步裁切
        let _ = st.undo();
        assert!(st.selected_content_cropped(), "撤销应恢复裁切");
        // 只影响选中的片段
        st.restore_selected_content().unwrap();
        st.clear_selection();
        st.selected_clip = Some(0);
        st.selected_clips = vec![0];
        st.crop_selected_content(CropMode::KeepTop).unwrap();
        assert_eq!(st.clips[0].params.uv_crop, [0.0, 0.0, 1.0, 0.5]);
        if let Some(other) = st.clips.iter().enumerate().find(|(i, _)| *i != 0) {
            assert_eq!(other.1.params.uv_crop, crate::vfx_render::UV_CROP_FULL, "未选中的片段不应被切");
        }
        // doc 往返保留裁切；老工程没有 uv_crop 时默认整张
        let doc = params_to_doc(&st.clips[0].params);
        assert_eq!(doc.uv_crop, [0.0, 0.0, 1.0, 0.5]);
        let back = params_from_doc(&doc, &st.clips[0].params, st.clips[0].kind);
        assert_eq!(back.uv_crop, [0.0, 0.0, 1.0, 0.5]);
        let old: editor_core::project::VfxParamsDoc = serde_json::from_str("{}").unwrap();
        assert_eq!(old.uv_crop, crate::vfx_render::UV_CROP_FULL, "旧工程应默认整张材质");
        // 舞台多了「空舞台」「自定义」「半透明」选项
        assert_eq!(STAGE_NAMES.len(), 6);
        assert_eq!(STAGE_NAMES[3], "空舞台");
        assert_eq!(STAGE_NAMES[4], "自定义");
        assert_eq!(STAGE_NAMES[5], "半透明");
    }

    #[test]
    fn s77_crop_keep_rect_tracks_exact_uv_box() {
        // 右栏内容拆分小图：高亮区必须按真实 UV 矩形画，四分之一不能再整格点亮
        let inner = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 50.0));
        let full = crop_keep_rect(inner, crate::vfx_render::UV_CROP_FULL);
        assert_eq!((full.left(), full.top(), full.right(), full.bottom()), (0.0, 0.0, 100.0, 50.0));
        let quarter = crop_keep_rect(inner, [0.25, 0.0, 0.5, 1.0]);
        assert!((quarter.left() - 25.0).abs() < 1e-4, "{quarter:?}");
        assert!((quarter.right() - 50.0).abs() < 1e-4, "{quarter:?}");
        assert!((quarter.top() - 0.0).abs() < 1e-4 && (quarter.bottom() - 50.0).abs() < 1e-4);
        let tl = crop_keep_rect(inner, [0.0, 0.0, 0.5, 0.5]);
        assert!((tl.right() - 50.0).abs() < 1e-4 && (tl.bottom() - 25.0).abs() < 1e-4);
        // 非法输入走 clamp，和渲染层一致
        let bad = crop_keep_rect(inner, [f32::NAN, 0.0, 1.0, 1.0]);
        assert_eq!((bad.left(), bad.right()), (0.0, 100.0));
    }

    #[test]
    fn s67_viewport_menu_has_content_split_and_keep_only() {
        let mut st = VfxState::new();
        st.select(0);
        st.split_all_layers_for_test();
        st.clear_selection();
        let items = st.viewport_menu_items(None);
        let labels: Vec<&str> = items.iter().map(|it| it.label.as_str()).collect();
        for need in ["只留左半", "只留右半", "只留上半", "只留下半", "还原整张材质"] {
            assert!(labels.iter().any(|l| l.contains(need)), "视口右键菜单缺：{need} / {labels:?}");
        }
        assert!(matches!(items[0].exec, crate::cmd::Exec::VfxContentCrop(0)));
        assert!(matches!(items[4].exec, crate::cmd::Exec::VfxContentRestore));
        let with_clip = st.viewport_menu_items(Some(0));
        assert!(with_clip.iter().any(|it| it.label.contains("只保留此组件")));
        assert!(with_clip.iter().any(|it| it.label.contains("在此处切开") || it.label.contains("在播放头分割")));
        // 第 76 轮：隐藏 / 孤立后必须处处有「显示全部组件」入口（顶部常驻 + 视口右键首项）
        assert!(!st.has_layer_view_filter());
        let k0 = st.clips[0].kind;
        let l0 = st.clips[0].layer;
        st.isolate_layer_only(k0, l0);
        assert!(st.has_layer_view_filter());
        let filtered = st.viewport_menu_items(Some(0));
        assert!(matches!(filtered[0].exec, crate::cmd::Exec::VfxShowAllComponents));
        assert!(filtered[0].label.contains("显示全部组件"));
        assert!(st.clear_layer_view_filter());
        assert!(!st.has_layer_view_filter());
        let after = st.viewport_menu_items(Some(0));
        assert!(!after.iter().any(|it| it.label.contains("显示全部组件")));
        // 反复切到不足 3% 后拒绝继续并提示还原
        for _ in 0..12 {
            let _ = st.crop_selected_content(CropMode::KeepLeft);
        }
        let err = st.crop_selected_content(CropMode::KeepLeft).unwrap_err();
        assert!(err.contains("还原整张"), "{err}");
    }

    #[test]
    fn s78_tex_override_targets_undo_persist_and_split_safe() {
        let dir = std::env::temp_dir().join(format!("trit-tex-override-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let png = dir.join("custom_diamond.png");
        let img = image::RgbaImage::from_pixel(12, 6, image::Rgba([255, 80, 20, 200]));
        img.save(&png).unwrap();
        let path = png.display().to_string();

        let mut st = VfxState::new();
        st.select(0);
        assert_eq!(st.tex_override_target_index(), Some(0));
        assert!(st.current_tex_override().is_none());
        assert!(st.open_tex_dialog().is_ok());
        assert!(st.tex_dialog_open);

        let msg = st.apply_tex_override_to_target(&path).unwrap();
        assert!(msg.contains("12×6"), "{msg}");
        assert_eq!(st.current_tex_override().as_deref(), Some(path.as_str()));
        assert_eq!(st.render_clips()[0].tex_override, path);
        // 存盘 → 重开保留
        let docs = st.clip_docs();
        assert_eq!(docs[0].tex_override, path);
        let mut re = VfxState::new();
        re.clips_from_docs(&docs);
        assert_eq!(re.clips[0].tex_override, path);

        // 撤销 / 重做（clip 内容比较必须包含 tex_override）
        st.undo();
        assert!(st.current_tex_override().is_none());
        st.redo();
        assert_eq!(st.current_tex_override().as_deref(), Some(path.as_str()));

        // 整层拆 8 层：不复制同一张图 8 次；未选中时不能换贴图；选中某个组件后可以单独换
        st.split_all_layers_for_test();
        st.clear_selection();
        assert!(st.clips.iter().all(|c| c.tex_override.is_empty()));
        assert!(st.tex_override_target_index().is_none());
        let err = st.apply_tex_override_to_target(&path).unwrap_err();
        assert!(err.contains("选中"), "{err}");
        st.selected_clip = Some(st.clips.len() - 1);
        st.apply_tex_override_to_target(&path).unwrap();
        assert_eq!(
            st.current_tex_override().as_deref(),
            Some(path.as_str())
        );
        assert!(st.clips[..st.clips.len() - 1].iter().all(|c| c.tex_override.is_empty()));
        st.restore_tex_override().unwrap();
        assert!(st.current_tex_override().is_none());

        // 输入校验：不存在 / 非 PNG
        assert!(st.apply_tex_override_to_target("D:/no/such/file.png").is_err());
        let txt = dir.join("note.txt");
        fs::write(&txt, "not png").unwrap();
        let err = st.apply_tex_override_to_target(&txt.display().to_string()).unwrap_err();
        assert!(err.contains("PNG"), "{err}");

        // 着色器没有贴图
        let shader = st.effects.iter().position(|e| e.kind >= 8 && !VfxState::kind_has_texture(e.kind));
        if let Some(idx) = shader {
            assert!(!VfxState::kind_has_texture(st.effects[idx].kind));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn s79_tex_formats_sheet_persist_undo_and_reset() {
        let dir = std::env::temp_dir().join(format!("trit-vfx-s79-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut st = VfxState::new();
        let target = st.tex_override_target_index().expect("整套火焰片段可换贴图");

        // PNG：换完是整张静态，动画关闭
        let png = dir.join("sheet.png");
        image::RgbaImage::from_pixel(64, 64, image::Rgba([255, 90, 20, 255]))
            .save(&png)
            .unwrap();
        let msg = st.apply_tex_override_to_target(&png.display().to_string()).unwrap();
        assert!(msg.contains("PNG"), "{msg}");
        assert_eq!(st.clips[target].tex_sheet, TexSheetCfg::default());
        assert!(!st.clips[target].tex_sheet.is_animated());

        // 序列帧：4×4 @ 12 fps → 16 帧循环
        let msg = st.set_tex_sheet_target(4, 4, 12.0, 0).unwrap();
        assert!(msg.contains("4×4"), "{msg}");
        assert!(msg.contains("16 帧"), "{msg}");
        let cfg = st.clips[target].tex_sheet;
        assert!(cfg.is_sheet() && cfg.is_animated());
        assert_eq!(cfg.frame_count(), 16);
        assert_eq!(st.render_clips()[target].tex_sheet, cfg);
        // 越界夹紧：0 列 / 99 行 / 999 fps → 1×32 / 60 fps
        let clamped = TexSheetCfg { cols: 0, rows: 99, fps: 999.0, frames: 0 }.clamped();
        assert_eq!((clamped.cols, clamped.rows, clamped.fps), (1, 32, 60.0));
        // 只播前 6 帧（末行不满的图集）
        st.set_tex_sheet_target(4, 4, 8.0, 6).unwrap();
        assert_eq!(st.clips[target].tex_sheet.frame_count(), 6);

        // 存盘 → 重开保留列 × 行 / 帧率 / 帧数
        let docs = st.clip_docs();
        assert_eq!(docs[target].tex_sheet, st.clips[target].tex_sheet);
        let mut re = VfxState::new();
        re.clips_from_docs(&docs);
        assert_eq!(re.clips[target].tex_sheet, st.clips[target].tex_sheet);
        // 旧工程没有 tex_sheet 字段 → 默认整张静态
        let mut old = docs.clone();
        old[target].tex_sheet = TexSheetCfg::default();
        let mut re_old = VfxState::new();
        re_old.clips_from_docs(&old);
        assert!(!re_old.clips[target].tex_sheet.is_sheet());

        // 撤销 / 重做序列帧设置（clips_equal 必须比较 tex_sheet）
        st.undo();
        assert_eq!(st.clips[target].tex_sheet.frames, 0);
        st.undo();
        assert!(!st.clips[target].tex_sheet.is_sheet());
        st.redo();
        assert_eq!((st.clips[target].tex_sheet.cols, st.clips[target].tex_sheet.rows), (4, 4));

        // 换另一张图 → 序列帧切法复位（避免新图被旧网格切碎）
        let png2 = dir.join("other.png");
        image::RgbaImage::from_pixel(32, 32, image::Rgba([20, 220, 255, 255]))
            .save(&png2)
            .unwrap();
        st.apply_tex_override_to_target(&png2.display().to_string()).unwrap();
        assert_eq!(st.clips[target].tex_sheet, TexSheetCfg::default());
        // 没换贴图不能设序列帧
        st.restore_tex_override().unwrap();
        assert!(st.set_tex_sheet_target(2, 2, 12.0, 0).is_err());

        // JPG / GIF 也接受（GIF 提示动图自动播放）
        let jpg = dir.join("tex.jpg");
        let rgb = vec![180u8; 32 * 32 * 3];
        image::save_buffer_with_format(&jpg, &rgb, 32, 32, image::ColorType::Rgb8, image::ImageFormat::Jpeg)
            .unwrap();
        let msg = st.apply_tex_override_to_target(&jpg.display().to_string()).unwrap();
        assert!(msg.contains("JPG"), "{msg}");
        let gif = dir.join("anim.gif");
        {
            let file = fs::File::create(&gif).unwrap();
            let mut enc = image::codecs::gif::GifEncoder::new(file);
            for c in [[255u8, 0, 0, 255], [0, 255, 0, 255]] {
                let frame = image::Frame::from_parts(
                    image::RgbaImage::from_pixel(16, 16, image::Rgba(c)),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(100, 1),
                );
                enc.encode_frame(frame).unwrap();
            }
        }
        let msg = st.apply_tex_override_to_target(&gif.display().to_string()).unwrap();
        assert!(msg.contains("GIF"), "{msg}");
        assert!(msg.contains("自动"), "{msg}");
        assert!(VfxState::tex_path_is_gif(&gif.display().to_string()));
        // 不支持的文本文件 → 明确报错
        let txt = dir.join("note.txt");
        fs::write(&txt, "not an image").unwrap();
        let err = st.apply_tex_override_to_target(&txt.display().to_string()).unwrap_err();
        assert!(err.contains("PNG") && err.contains("GIF"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
