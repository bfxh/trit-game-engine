//! 外部特效库：把随程序打包的 `assets/vfx/library.json` + `assets/vfx/sheets.bin`
//! 延迟解析成运行期表，给特效工作区提供 1000+ 套可直接选中、拆分、组合的特效。
//!
//! 原生 8 套仍走 `vfx_render` 里的手写配方；这里只负责外部的两类：
//! - 序列帧（PVFX / 像素）：整张精灵表 + 帧网格参数，画的时候按时间取一帧；
//! - 引擎层（Effekseer 转换）：若干带贴图、关键帧范围、数量、寿命、时间偏移的粒子层。

use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::vfx_render::LayerDef;

/// 精灵表 PNG 合并包（与 `library.json` 里的 offset/len 对应）。
pub const SHEETS_BIN: &[u8] = include_bytes!("../assets/vfx/sheets.bin");
const LIBRARY_JSON: &str = include_str!("../assets/vfx/library.json");

#[derive(Clone, Copy, Debug)]
pub struct TexInfo {
    pub off: usize,
    pub len: usize,
    pub w: u32,
    pub h: u32,
    pub nearest: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct ExtSheet {
    pub tex: usize,
    pub fw: f32,
    pub fh: f32,
    pub cols: u32,
    pub rows: u32,
    pub frames: u32,
    pub fps: f32,
    pub looping: bool,
    pub world: f32,
    pub add: bool,
    /// 贴地素材：按地面透视四边形铺放（法阵 / 脉冲环 / 地裂 / 裂隙），不竖立成 billboard。
    pub flat: bool,
}

/// 引擎环带层的绘制参数。
#[derive(Clone, Copy, Debug)]
pub struct ExtRing {
    /// 内缘半径 / 外缘半径（0..0.97）。
    pub inner: f32,
    /// 圆周分段数。
    pub segs: u32,
    /// 0 = 贴地法阵圈（XZ 平面透视），1 = 朝镜头圆环（屏幕圆）。
    pub mode: u8,
}

/// 沿寿命均匀采样的曲线点数（与库数据里的 pos/scl/rot/col 数组长度一致）。
pub const EXT_KEYS: usize = 12;

#[derive(Clone, Debug)]
pub struct ExtLayer {
    pub tex: usize,
    /// 贴图子矩形 `[u0, v0, u1, v1]`。
    pub uv: [f32; 4],
    pub p0: [f32; 3],
    pub p1: [f32; 3],
    /// 世界尺寸（宽、高，单位米）。
    pub s0: [f32; 2],
    pub s1: [f32; 2],
    /// 旋转（度）。
    pub rot0: f32,
    pub rot1: f32,
    pub c0: [u8; 4],
    pub c1: [u8; 4],
    pub count: u32,
    pub life: f32,
    pub offset: f32,
    pub interval: f32,
    pub fade_in: f32,
    pub fade_out: f32,
    pub add: bool,
    /// 序列帧动画：`([列, 行], 每秒帧数)`。
    pub anim: Option<([u32; 2], f32)>,
    /// 逐粒子位置曲线（12 个采样点，沿寿命 0..1）；空时退回 p0→p1 直线。
    /// 若 `parent` 非空，这里的坐标是相对父层粒子位置的偏移。
    pub pos: Vec<[f32; 3]>,
    /// 逐粒子尺寸曲线（宽、高，米）。
    pub scl: Vec<[f32; 2]>,
    /// 逐粒子旋转曲线（度）。
    pub rot: Vec<f32>,
    /// 逐粒子颜色曲线（RGBA）。
    pub col: Vec<[u8; 4]>,
    /// 父层下标：子层粒子跟着父层粒子一起动（父子随动）。
    pub parent: Option<usize>,
    /// 环带绘制参数（Effekseer Ring 渲染）：按圆周扫 UV。
    pub ring: Option<ExtRing>,
}

impl ExtLayer {
    fn curve_idx(&self, n: usize, a01: f32) -> (usize, usize, f32) {
        let last = n.saturating_sub(1);
        let x = a01.clamp(0.0, 1.0) * last as f32;
        let i0 = (x.floor() as usize).min(last);
        let i1 = (i0 + 1).min(last);
        (i0, i1, x - i0 as f32)
    }
    pub fn pos_at(&self, a01: f32) -> [f32; 3] {
        if self.pos.len() >= 2 {
            let (i0, i1, f) = self.curve_idx(self.pos.len(), a01);
            let (a, b) = (self.pos[i0], self.pos[i1]);
            [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f]
        } else {
            let t = a01.clamp(0.0, 1.0);
            [
                self.p0[0] + (self.p1[0] - self.p0[0]) * t,
                self.p0[1] + (self.p1[1] - self.p0[1]) * t,
                self.p0[2] + (self.p1[2] - self.p0[2]) * t,
            ]
        }
    }
    pub fn scl_at(&self, a01: f32) -> [f32; 2] {
        if self.scl.len() >= 2 {
            let (i0, i1, f) = self.curve_idx(self.scl.len(), a01);
            let (a, b) = (self.scl[i0], self.scl[i1]);
            [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]
        } else {
            let t = a01.clamp(0.0, 1.0);
            [
                self.s0[0] + (self.s1[0] - self.s0[0]) * t,
                self.s0[1] + (self.s1[1] - self.s0[1]) * t,
            ]
        }
    }
    pub fn rot_at(&self, a01: f32) -> f32 {
        if self.rot.len() >= 2 {
            let (i0, i1, f) = self.curve_idx(self.rot.len(), a01);
            self.rot[i0] + (self.rot[i1] - self.rot[i0]) * f
        } else {
            let t = a01.clamp(0.0, 1.0);
            self.rot0 + (self.rot1 - self.rot0) * t
        }
    }
    pub fn col_at(&self, a01: f32) -> [u8; 4] {
        if self.col.len() >= 2 {
            let (i0, i1, f) = self.curve_idx(self.col.len(), a01);
            let (a, b) = (self.col[i0], self.col[i1]);
            let mut out = [0u8; 4];
            for k in 0..4 {
                out[k] = (a[k] as f32 + (b[k] as f32 - a[k] as f32) * f).round().clamp(0.0, 255.0) as u8;
            }
            out
        } else {
            let t = a01.clamp(0.0, 1.0);
            let mut out = [0u8; 4];
            for k in 0..4 {
                out[k] = (self.c0[k] as f32 + (self.c1[k] as f32 - self.c0[k] as f32) * t)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
            out
        }
    }
}

#[derive(Deserialize, Clone, Copy)]
struct RawRing {
    #[serde(default)]
    inner: f32,
    #[serde(default = "ring_segs_default")]
    segs: u32,
    #[serde(default)]
    mode: u8,
}

fn ring_segs_default() -> u32 {
    36
}

pub struct LibEffect {
    pub key: &'static str,
    /// 规范原名（库内稳定标识，落盘 / 自定义分类都按它走）。
    pub name: &'static str,
    /// 纯中文显示名。
    pub zh: &'static str,
    /// 纯英文显示名。
    pub en: &'static str,
    /// 1 = 引擎转换，2 = 序列帧（PVFX），3 = 像素特效，4 = 写实，5 = 二次元，6 = 风格化，7 = 实时着色器（GLSL）。
    pub source: u8,
    pub dur: f32,
    pub size_mb: f32,
    pub accent: [u8; 3],
    pub sheet: Option<ExtSheet>,
    pub layers: Vec<ExtLayer>,
    /// 给「按组件拆分」用的层定义（名字 + 轨道），与 `layers` 一一对应。
    pub defs: &'static [LayerDef],
    /// 高光时刻（秒）：卡片缩略图 / 未选中静态预览停在这一刻，不再统一取 38% 落到尾段。
    pub hero: f32,
    /// 实时着色器特效在 `shader_fx` 里的编号（普通贴图 / 序列帧特效为 None）。
    pub shader: Option<u8>,
}

pub struct Library {
    pub textures: Vec<TexInfo>,
    pub effects: Vec<LibEffect>,
    index: HashMap<&'static str, usize>,
}

#[derive(Deserialize)]
struct RawLib {
    textures: Vec<RawTex>,
    effects: Vec<RawEffect>,
}

#[derive(Deserialize)]
struct RawTex {
    id: String,
    off: usize,
    len: usize,
    w: u32,
    h: u32,
    #[serde(default)]
    nearest: bool,
}

#[derive(Deserialize)]
struct RawEffect {
    key: String,
    name: String,
    #[serde(default)]
    zh: String,
    #[serde(default)]
    en: String,
    #[serde(default)]
    source: u8,
    #[serde(default = "one")]
    dur: f32,
    #[serde(default)]
    accent: Option<[u8; 3]>,
    #[serde(default)]
    sheet: Option<RawSheet>,
    #[serde(default)]
    layers: Vec<RawLayer>,
}

fn one() -> f32 {
    1.0
}

#[derive(Deserialize)]
struct RawSheet {
    tex: String,
    fw: f32,
    fh: f32,
    cols: u32,
    rows: u32,
    frames: u32,
    fps: f32,
    #[serde(rename = "loop", default)]
    looping: bool,
    world: f32,
    #[serde(default)]
    add: bool,
    #[serde(default)]
    flat: bool,
}

#[derive(Deserialize)]
struct RawLayer {
    #[serde(default)]
    name: String,
    /// 纯中文显示名（留空时回退原名）。
    #[serde(default)]
    zh: String,
    /// 纯英文显示名（留空时回退原名）。
    #[serde(default)]
    en: String,
    /// 打包时按名字 / 贴图判断的轨道（0 光效 · 1 粒子 · 2 法阵/贴地）；缺省时再按粒子数兜底。
    #[serde(default)]
    track: Option<u8>,
    tex: String,
    uv: [f32; 4],
    p0: [f32; 3],
    p1: [f32; 3],
    s0: [f32; 2],
    s1: [f32; 2],
    #[serde(default)]
    rot0: f32,
    #[serde(default)]
    rot1: f32,
    c0: [u8; 4],
    c1: [u8; 4],
    #[serde(default = "one_u32")]
    count: u32,
    #[serde(default = "one")]
    life: f32,
    #[serde(default)]
    offset: f32,
    #[serde(default)]
    interval: f32,
    #[serde(default)]
    fade_in: f32,
    #[serde(default)]
    fade_out: f32,
    #[serde(default)]
    add: bool,
    #[serde(default)]
    anim: Option<RawAnim>,
    #[serde(default)]
    pos: Vec<[f32; 3]>,
    #[serde(default)]
    scl: Vec<[f32; 2]>,
    #[serde(default)]
    rot: Vec<f32>,
    #[serde(default)]
    col: Vec<[u8; 4]>,
    #[serde(default)]
    parent: Option<usize>,
    #[serde(default)]
    ring: Option<RawRing>,
}

fn one_u32() -> u32 {
    1
}

#[derive(Deserialize)]
struct RawAnim {
    cols: u32,
    rows: u32,
    fps: f32,
}

impl Library {
    fn build() -> Self {
        let raw: RawLib = match serde_json::from_str(LIBRARY_JSON) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("vfx library parse failed: {e}");
                RawLib {
                    textures: Vec::new(),
                    effects: Vec::new(),
                }
            }
        };
        let mut tex_index: HashMap<String, usize> = HashMap::new();
        let mut textures = Vec::with_capacity(raw.textures.len());
        for (i, t) in raw.textures.iter().enumerate() {
            tex_index.insert(t.id.clone(), i);
            textures.push(TexInfo {
                off: t.off,
                len: t.len,
                w: t.w,
                h: t.h,
                nearest: t.nearest,
            });
        }
        let n_tex = textures.len();
        let tex_of = |id: &str| -> Option<usize> {
            tex_index.get(id).copied().filter(|&i| i < n_tex)
        };

        let mut effects = Vec::with_capacity(raw.effects.len());
        let mut index = HashMap::new();
        for (ei, e) in raw.effects.into_iter().enumerate() {
            let key: &'static str = Box::leak(e.key.into_boxed_str());
            let raw_name = e.name.clone();
            let name: &'static str = Box::leak(e.name.into_boxed_str());
            let zh: &'static str = if e.zh.trim().is_empty() || e.zh == raw_name {
                name
            } else {
                Box::leak(e.zh.into_boxed_str())
            };
            let en: &'static str = if e.en.trim().is_empty() || e.en == raw_name {
                name
            } else {
                Box::leak(e.en.into_boxed_str())
            };
            let mut dur = if e.dur.is_finite() && e.dur > 0.05 { e.dur } else { 1.0 };
            let accent = e.accent.unwrap_or([255, 255, 255]);

            let mut size_mb = 0.0f32;
            let mut sheet = None;
            let mut layers = Vec::new();
            let mut defs: Vec<LayerDef> = Vec::new();

            if let Some(s) = e.sheet {
                if let Some(ti) = tex_of(&s.tex) {
                    let t = textures[ti];
                    size_mb = t.w as f32 * t.h as f32 * 4.0 / 1_000_000.0;
                    let frames = s.frames.max(1).min(s.cols.max(1).saturating_mul(s.rows.max(1)));
                    // 序列帧原画四周留白多、实际像素集中在中间一小块：PVFX 放大到 1.4 倍，
                    // 否则在舞台 / 卡片里只有一个小点；像素图本身填得比较满，保持原尺寸。
                    let sheet_scale = if e.source == 2 { 1.4 } else { 1.0 };
                    sheet = Some(ExtSheet {
                        tex: ti,
                        fw: s.fw.max(1.0),
                        fh: s.fh.max(1.0),
                        cols: s.cols.max(1),
                        rows: s.rows.max(1),
                        frames,
                        fps: s.fps.max(1.0),
                        looping: s.looping,
                        world: (s.world * sheet_scale).clamp(0.2, 6.0),
                        add: s.add,
                        flat: s.flat,
                    });
                    // 序列帧整套就是一个组件：组件名直接用特效名，组件库里一眼能区分、也能按名字搜到
                    let track = if s.flat {
                        2
                    } else if name.to_lowercase().contains("smoke")
                        || name.to_lowercase().contains("dust")
                    {
                        1
                    } else {
                        0
                    };
                    defs.push(LayerDef { name, zh, en, track });
                }
            } else {
                for (li, l) in e.layers.into_iter().enumerate() {
                    let Some(ti) = tex_of(&l.tex) else { continue };
                    let empty_name = l.name.trim().is_empty();
                    let nm: &'static str = if empty_name {
                        Box::leak(format!("层 {}", li + 1).into_boxed_str())
                    } else {
                        Box::leak(l.name.into_boxed_str())
                    };
                    let zh_ref: &'static str = if l.zh.trim().is_empty() || l.zh == nm {
                        if empty_name {
                            Box::leak(format!("层{}", li + 1).into_boxed_str())
                        } else {
                            nm
                        }
                    } else {
                        Box::leak(l.zh.into_boxed_str())
                    };
                    let en_ref: &'static str = if l.en.trim().is_empty() || l.en == nm {
                        if empty_name {
                            Box::leak(format!("Layer {}", li + 1).into_boxed_str())
                        } else {
                            nm
                        }
                    } else {
                        Box::leak(l.en.into_boxed_str())
                    };
                    let track = l.track.filter(|t| *t <= 2).unwrap_or_else(|| {
                        if l.count > 1 {
                            1
                        } else if l.add {
                            0
                        } else {
                            1
                        }
                    });
                    defs.push(LayerDef { name: nm, zh: zh_ref, en: en_ref, track });
                    layers.push(ExtLayer {
                        tex: ti,
                        uv: l.uv,
                        p0: l.p0,
                        p1: l.p1,
                        s0: l.s0,
                        s1: l.s1,
                        rot0: l.rot0,
                        rot1: l.rot1,
                        c0: l.c0,
                        c1: l.c1,
                        count: l.count.clamp(1, 48),
                        life: l.life.max(0.02),
                        offset: l.offset.max(0.0),
                        interval: l.interval.max(0.0),
                        fade_in: l.fade_in.max(0.0),
                        fade_out: l.fade_out.max(0.0),
                        add: l.add,
                        anim: l.anim.map(|a| ([a.cols.max(1), a.rows.max(1)], a.fps.max(1.0))),
                        pos: if l.pos.len() == EXT_KEYS && l.pos.iter().all(|p| p.iter().all(|v| v.is_finite())) {
                            l.pos
                        } else {
                            Vec::new()
                        },
                        scl: if l.scl.len() == EXT_KEYS && l.scl.iter().all(|p| p.iter().all(|v| v.is_finite())) {
                            l.scl
                        } else {
                            Vec::new()
                        },
                        rot: if l.rot.len() == EXT_KEYS && l.rot.iter().all(|v| v.is_finite()) {
                            l.rot
                        } else {
                            Vec::new()
                        },
                        col: if l.col.len() == EXT_KEYS { l.col } else { Vec::new() },
                        parent: l.parent.filter(|&p| p < li),
                        ring: l.ring.map(|r| ExtRing {
                            inner: r.inner.clamp(0.0, 0.97),
                            segs: r.segs.clamp(8, 72),
                            mode: r.mode.min(1),
                        }),
                    });
                }
                let mut seen = std::collections::HashSet::new();
                for l in &layers {
                    if seen.insert(l.tex) {
                        let t = textures[l.tex];
                        size_mb += t.w as f32 * t.h as f32 * 4.0 / 1_000_000.0;
                    }
                }
                if layers.is_empty() {
                    continue;
                }
                // 引擎工程标称时长常常比实际有内容的尾段长很多（后面几秒什么都没有，循环时像卡死），
                // 按各层最晚结束时间收一下；至少保留 0.25 秒。
                let active_end = layers
                    .iter()
                    .map(|l| {
                        l.offset
                            + (l.count.saturating_sub(1)) as f32 * l.interval
                            + l.life
                    })
                    .fold(0.0f32, f32::max);
                if active_end > 0.1 {
                    dur = dur.min(active_end.max(0.25));
                }
            }
            if sheet.is_none() && layers.is_empty() {
                continue;
            }
            let hero = if sheet.is_some() {
                (dur * 0.38).clamp(0.04, dur.max(0.04))
            } else {
                engine_hero_time(&layers, &defs, dur)
            };
            let defs: &'static [LayerDef] = Box::leak(defs.into_boxed_slice());
            index.insert(key, effects.len());
            effects.push(LibEffect {
                key,
                name,
                zh,
                en,
                source: e.source,
                dur,
                size_mb: (size_mb * 100.0).round() / 100.0,
                accent,
                sheet,
                layers,
                hero,
                defs,
                shader: None,
            });
            let _ = ei;
        }
        // 实时着色器特效（GLSL）：程序代码内置，不需要贴图 / sheets.bin。
        // 每套只有 1 个「着色器核心」组件层，整套特效仍按用户明确点「拆分」才拆。
        for sd in crate::shader_fx::defs() {
            let defs: &'static [LayerDef] = Box::leak(Box::new([LayerDef {
                name: sd.key,
                zh: sd.zh,
                en: sd.en,
                track: 0,
            }]));
            index.insert(sd.key, effects.len());
            effects.push(LibEffect {
                key: sd.key,
                name: sd.key,
                zh: sd.zh,
                en: sd.en,
                source: 7,
                dur: sd.dur,
                size_mb: 0.0,
                accent: sd.accent,
                sheet: None,
                layers: Vec::new(),
                defs,
                hero: (sd.dur * 0.45).clamp(0.15, sd.dur),
                shader: Some(sd.id),
            });
        }
        Self {
            textures,
            effects,
            index,
        }
    }

    pub fn index_of_key(&self, key: &str) -> Option<usize> {
        self.index.get(key).copied()
    }
}

/// 还没构建全量库时的外部特效数量提示（不解析 4.7 MB JSON，只数出现次数 + 内置着色器数量）。
/// 给「懒加载还没触发」的界面（设置页 / 状态栏）显示总数用；单测保证与 `lib().effects.len()` 对齐。
pub fn effect_count_hint() -> usize {
    LIBRARY_JSON.matches("\"key\":\"").count() + crate::shader_fx::defs().len()
}

/// 引擎特效的高光时刻：按每层粒子在 t 时刻的「可见线性尺寸 × 淡入淡出 × 不透明度」求和取峰值。
/// 引擎各层寿命差异很大（主火 0.25 s、余烬 2 s），固定取 38% 时长经常落在爆发结束后的空尾段；
/// 用线性尺寸而不是面积，避免开场那颗巨大的闪光贴图把峰值锁死在 0.04 s；
/// 闪光 / 光晕 / 模糊这类过渡层只算 0.35 权重，让峰值落在火团 / 爆发本体上（而不是开场的白闪）。
fn engine_hero_time(layers: &[ExtLayer], defs: &[LayerDef], dur: f32) -> f32 {
    let smooth = |a: f32, b: f32, x: f32| -> f32 {
        let u = if b > a {
            ((x - a) / (b - a)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        u * u * (3.0 - 2.0 * u)
    };
    let layer_weight = |i: usize| -> f32 {
        let Some(d) = defs.get(i) else { return 1.0 };
        let n = d.name.to_lowercase();
        if ["flash", "glow", "halo", "blur", "light"]
            .iter()
            .any(|x| n.contains(x))
        {
            0.35
        } else {
            1.0
        }
    };
    let mut best_t = 0.0f32;
    let mut best_s = 0.0f32;
    let mut t = 0.0f32;
    let end = dur.max(0.02);
    while t <= end + 1e-4 {
        let mut s = 0.0f32;
        for (li, l) in layers.iter().enumerate() {
            let lw = layer_weight(li);
            for i in 0..l.count {
                let age = t - (l.offset + i as f32 * l.interval);
                if !(0.0..=l.life).contains(&age) {
                    continue;
                }
                let a01 = (age / l.life).clamp(0.0, 1.0);
                let [w, h] = l.scl_at(a01);
                if w <= 0.0008 || h <= 0.0008 {
                    continue;
                }
                let mut env = 1.0f32;
                if l.fade_in > 1e-4 {
                    env *= smooth(0.0, l.fade_in.min(l.life), age);
                }
                if l.fade_out > 1e-4 {
                    let fo = l.fade_out.min(l.life);
                    env *= 1.0 - smooth(l.life - fo, l.life, age);
                }
                if env <= 0.01 {
                    continue;
                }
                let len = (w * h).sqrt();
                let ca = l.col_at(a01)[3];
                s += lw * len * env * (0.6 + 0.4 * ca as f32 / 255.0);
            }
        }
        if s > best_s {
            best_s = s;
            best_t = t;
        }
        t += 0.03;
    }
    best_t.clamp(0.02, end)
}

static LIB: OnceLock<Library> = OnceLock::new();

pub fn lib() -> &'static Library {
    LIB.get_or_init(|| {
        let t0 = std::time::Instant::now();
        let l = Library::build();
        if std::env::var("TRIT_PERF_LOG").map_or(false, |v| v == "1") {
            let layers: usize = l.effects.iter().map(|e| e.layers.len()).sum();
            eprintln!(
                "[perf] vfx_lib::build {:.1} ms · {} 套特效 · {} 张纹理 · {} 个组件",
                t0.elapsed().as_secs_f64() * 1000.0,
                l.effects.len(),
                l.textures.len(),
                layers
            );
        }
        l
    })
}

/// 解码一张外部纹理成 RGBA 像素（只做一次，之后由渲染器缓存为 egui 贴图）。
pub fn decode_texture(tex: usize) -> Option<(u32, u32, Vec<u8>, bool)> {
    let l = lib();
    let t = l.textures.get(tex)?;
    let end = t.off.checked_add(t.len)?;
    let bytes = SHEETS_BIN.get(t.off..end)?;
    let dynimg = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
    let no_alpha = matches!(
        dynimg.color(),
        image::ColorType::Rgb8 | image::ColorType::L8
    );
    let mut img = dynimg.into_rgba8();
    let (w, h) = img.dimensions();
    // 有 Alpha 通道但整张全不透明的贴图（黑底发光图被存成了 RGBA）：同样按黑底键出，
    // 否则整块黑方块糊在场景里（实测 176 张引擎贴图里有 80 张是这种）
    let opaque_alpha = img.pixels().all(|p| p.0[3] >= 250);
    if no_alpha || opaque_alpha {
        key_out_dark_background(&mut img);
    }
    normalize_gray_glow(&mut img);
    Some((w, h, img.into_raw(), t.nearest))
}

/// 灰度发光贴图归一：整张图（有 alpha 的像素）几乎是灰阶（R≈G≈B）时，把 RGB 统一拉到纯白，
/// 让亮度只由 alpha 表达、颜色完全由层色决定（橙红火焰 / 蓝激光等更浓、不再被灰白冲淡偏白）。
/// 彩色贴图（火焰橙黄渐变、彩色法阵）不受影响。
fn normalize_gray_glow(img: &mut image::RgbaImage) {
    let mut n = 0usize;
    let mut diff = 0u64;
    let mut colored = 0usize;
    for p in img.pixels() {
        if p.0[3] < 24 {
            continue;
        }
        n += 1;
        let [r, g, b, _] = p.0;
        let d = (r as i32 - g as i32).abs() + (g as i32 - b as i32).abs() + (r as i32 - b as i32).abs();
        diff += d as u64;
        if d > 24 {
            colored += 1;
        }
    }
    if n < 16 || colored * 20 > n {
        return;
    }
    // 平均通道差 < 4/255 才认定为灰阶图（彩色贴图即使低饱和也会远超）
    if diff as f32 / n as f32 > 4.0 {
        return;
    }
    for p in img.pixels_mut() {
        if p.0[3] > 0 {
            p.0[0] = 255;
            p.0[1] = 255;
            p.0[2] = 255;
        }
    }
}

/// 没有 Alpha 通道的贴图（黑底发光图）：按最亮通道做键出，
/// 亮度 → 不透明度，颜色按原亮度反预乘还原，避免整块黑方块。
fn key_out_dark_background(img: &mut image::RgbaImage) {
    for p in img.pixels_mut() {
        let [r, g, b, _] = p.0;
        let m = r.max(g).max(b);
        if m <= 6 {
            p.0 = [0, 0, 0, 0];
        } else {
            let f = 255.0 / m as f32;
            p.0 = [
                ((r as f32 * f).round()).min(255.0) as u8,
                ((g as f32 * f).round()).min(255.0) as u8,
                ((b as f32 * f).round()).min(255.0) as u8,
                m,
            ];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_has_over_1000_effects_and_valid_refs() {
        let l = lib();
        assert!(l.effects.len() >= 1000, "特效数量 {}", l.effects.len());
        let mut keys = std::collections::HashSet::new();
        for e in &l.effects {
            assert!(keys.insert(e.key), "重复 key {}", e.key);
            assert!(!e.name.is_empty());
            assert!(e.dur > 0.0 && e.dur <= 12.0, "{} dur {}", e.key, e.dur);
            if let Some(s) = &e.sheet {
                let t = l.textures[s.tex];
                assert!(t.len > 0 && t.off + t.len <= SHEETS_BIN.len());
                assert!(s.frames <= s.cols * s.rows);
            } else if let Some(sid) = e.shader {
                assert_eq!(e.source, 7);
                assert!(e.layers.is_empty());
                assert_eq!(e.defs.len(), 1);
                assert_eq!(crate::shader_fx::def(sid).map(|d| d.key), Some(e.key));
            } else {
                assert!(!e.layers.is_empty());
                assert_eq!(e.layers.len(), e.defs.len());
                for layer in &e.layers {
                    let t = l.textures[layer.tex];
                    assert!(t.len > 0 && t.off + t.len <= SHEETS_BIN.len());
                    assert!(layer.life > 0.0);
                }
            }
        }
        assert!(l.effects.iter().any(|e| e.source == 1));
        assert!(l.effects.iter().any(|e| e.source == 2));
        assert!(l.effects.iter().any(|e| e.source == 3));
        assert!(l.effects.iter().any(|e| e.source == 4));
        assert!(l.effects.iter().any(|e| e.source == 5));
        assert!(l.effects.iter().any(|e| e.source == 6));
        assert!(l.effects.iter().any(|e| e.source == 7));
        // 第 80 轮：Godot / Unity / UE 引擎特效转换入库（source 8 / 9 / 10）
        assert_eq!(l.effects.iter().filter(|e| e.source == 8).count(), 30, "Godot 粒子场景");
        assert_eq!(l.effects.iter().filter(|e| e.source == 9).count(), 8, "Unity 粒子系统");
        assert_eq!(l.effects.iter().filter(|e| e.source == 10).count(), 5, "UE Niagara 源");
        assert!(l.effects.iter().any(|e| e.source >= 4 && e.sheet.map(|s| s.flat).unwrap_or(false)));
        assert!(l.effects.iter().filter(|e| e.source == 7).count() >= 20);
        assert!(l.effects.len() >= 1230, "三风格 +90 套后应超过 1230，当前 {}", l.effects.len());
    }

    #[test]
    fn combo_library_deduplicates_same_shapes_and_keeps_each_once() {
        let l = lib();
        // 第 72 轮：去掉「同形态换色 / 换动势」副本后，外部特效 = 旧库去重 2,156 + combo 348；
        // 第 73 轮追加实时着色器（GLSL）特效，不占贴图；第 80 轮追加 Godot 30 + Unity 8 + UE 5 = 43 套。
        let engine_n = l.effects.iter().filter(|e| (8..=10).contains(&e.source)).count();
        assert_eq!(engine_n, 43);
        assert_eq!(
            l.effects.len(),
            2504 + crate::shader_fx::defs().len() + engine_n,
            "去重外部特效 + 实时着色器 + 三引擎转换总条数"
        );
        let shaders: Vec<_> = l.effects.iter().filter(|e| e.source == 7).collect();
        assert_eq!(shaders.len(), crate::shader_fx::defs().len());
        let (mut zhs, mut ens) = (std::collections::HashSet::new(), std::collections::HashSet::new());
        for e in &shaders {
            assert!(e.shader.is_some());
            assert!(e.zh.starts_with(|c: char| !c.is_ascii()) || e.zh == e.en || !e.zh.is_empty());
            assert!(zhs.insert(e.zh), "着色器重复中文名 {}", e.zh);
            assert!(ens.insert(e.en), "着色器重复英文名 {}", e.en);
            assert!(e.dur >= 0.5);
        }
        let combo: Vec<_> = l.effects.iter().filter(|e| e.key.starts_with("combo:")).collect();
        assert_eq!(combo.len(), 348, "每个不同形态只留一套，不再按 25 配色复制 9000 套");
        let (mut zh, mut en) = (std::collections::HashSet::new(), std::collections::HashSet::new());
        let mut shapes = std::collections::HashSet::new();
        let mut per_style = [0usize; 3];
        for e in &combo {
            assert!(zh.insert(e.zh), "重复中文名 {}", e.zh);
            assert!(en.insert(e.en), "重复英文名 {}", e.en);
            assert!(e.source >= 4 && e.source <= 6);
            per_style[(e.source - 4) as usize] += 1;
            assert!((4..=6).contains(&e.layers.len()), "{} 层数 {}", e.key, e.layers.len());
            // 视觉形态指纹（颜色无关）：combo 内部互不重复
            let mut sig = format!("{:.2}|", e.dur);
            for x in &e.layers {
                sig.push_str(&format!(
                    "{}:{}:{:.2}:{:.2}:{:.2}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?};",
                    x.tex, x.count, x.life, x.offset, x.interval,
                    x.p0, x.p1, x.s0, x.s1, x.pos, x.scl, x.rot
                ));
            }
            assert!(shapes.insert(sig), "combo 里出现相同形态副本：{}", e.key);
        }
        assert_eq!(per_style, [116, 116, 116]);
        for preset in ["宏阔", "绵长", "回旋", "狂暴"] {
            let n = combo.iter().filter(|e| e.zh.ends_with(preset)).count();
            assert_eq!(n, 87, "每个动势预设 87 套（{}）", preset);
        }
    }

    
    #[test]
    fn decode_sample_texture_works() {
        let l = lib();
        let mut checked = 0;
        for (i, t) in l.textures.iter().enumerate().step_by(97) {
            let (w, h, px, _) = decode_texture(i).unwrap_or_else(|| panic!("decode tex {i} failed"));
            assert!(w > 0 && h > 0);
            assert_eq!(px.len(), (w * h * 4) as usize);
            assert!(t.w == w && t.h == h);
            checked += 1;
        }
        assert!(checked >= 5);
    }

    #[test]
    fn dark_background_key_out_turns_black_transparent_and_keeps_glow() {
        let mut img = image::RgbaImage::from_pixel(3, 1, image::Rgba([0, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([255, 128, 0, 255]));
        img.put_pixel(2, 0, image::Rgba([5, 3, 0, 255]));
        key_out_dark_background(&mut img);
        assert_eq!(img.get_pixel(0, 0).0[3], 0, "纯黑底键成全透明");
        assert_eq!(img.get_pixel(2, 0).0[3], 0, "接近黑的压缩噪点也键掉");
        let glow = img.get_pixel(1, 0).0;
        assert_eq!(glow[3], 255, "最亮通道当不透明度");
        assert_eq!(&glow[..3], &[255, 128, 0], "亮色原样保留（反预乘还原）");
        let mut dim = image::RgbaImage::from_pixel(1, 1, image::Rgba([64, 0, 0, 255]));
        key_out_dark_background(&mut dim);
        let g = dim.get_pixel(0, 0).0;
        assert_eq!((g[0], g[3]), (255, 64), "暗红提亮且半透明，不再是一块死黑");
    }

    #[test]
    fn opaque_alpha_engine_texture_gets_keyed_out() {
        let l = lib();
        let e = &l.effects[l.index_of_key("effekseer:AndrewFM01/electric_dust").unwrap()];
        assert_eq!(e.layers.len(), 2);
        for (i, layer) in e.layers.iter().enumerate() {
            let (w, h, px, _) = decode_texture(layer.tex).unwrap();
            let transparent = px.chunks(4).filter(|p| p[3] < 16).count();
            assert!(transparent > 0, "{} 的黑底应键成透明（{}x{}）", e.defs[i].name, w, h);
        }
    }

    #[test]
    fn engine_hero_time_hits_visible_peak_not_empty_tail() {
        let l = lib();
        for e in &l.effects {
            assert!(e.hero > 0.0 && e.hero <= e.dur + 1e-4, "{} hero={} dur={}", e.key, e.hero, e.dur);
            if e.sheet.is_some() {
                assert!((e.hero - (e.dur * 0.38).clamp(0.04, e.dur.max(0.04))).abs() < 1e-4, "{}", e.key);
            }
        }
        let get = |k: &str| l.effects[l.index_of_key(k).unwrap()].hero;
        // FireBall / Flame：主火在 0.3 s 内结束，固定 38% 会拍到空尾段；高光必须落在爆发段
        let fireball = get("effekseer:Pierre02_130/FireBall");
        assert!((0.1..0.6).contains(&fireball), "FireBall hero={fireball}");
        let flame = get("effekseer:Pierre01_130/Flame");
        assert!((0.12..0.35).contains(&flame), "Flame hero={flame}");
        // A_Salamander1：0.33 s 左右的爆发团
        let sala = get("effekseer:MAGICALxSPIRAL/A_Salamander1");
        assert!((0.18..0.55).contains(&sala), "Salamander hero={sala}");
        // Sword_Ember：主火在开头，真正的余烬拖尾在 2 s 之后，高光应落在尾段
        let ember = get("effekseer:Pierre02_130/Sword_Ember");
        assert!(ember > 1.8, "Sword_Ember hero={ember}");
    }

    #[test]
    fn s49_all_effects_and_layers_have_pure_zh_and_en_names() {
        let l = lib();
        let is_han = |c: char| ('\u{4e00}'..='\u{9fff}').contains(&c);
        let is_kana = |c: char| ('\u{3040}'..='\u{30ff}').contains(&c);
        let mut zh_seen = std::collections::HashSet::new();
        let mut en_seen = std::collections::HashSet::new();
        for e in &l.effects {
            assert!(!e.zh.is_empty() && !e.en.is_empty(), "{}", e.key);
            assert!(e.zh.chars().any(is_han), "中文名没有汉字 {} -> {}", e.key, e.zh);
            assert!(!e.zh.chars().any(|c| c.is_ascii_alphanumeric()), "中文名含英文/数字 {} -> {}", e.key, e.zh);
            assert!(!e.en.chars().any(|c| is_han(c) || is_kana(c)), "英文名含汉字/假名 {} -> {}", e.key, e.en);
            assert!(zh_seen.insert(e.zh), "中文名重复 {} -> {}", e.key, e.zh);
            assert!(en_seen.insert(e.en), "英文名重复 {} -> {}", e.key, e.en);
            assert_eq!(e.defs.len(), if e.sheet.is_some() || e.shader.is_some() { 1 } else { e.layers.len() }, "{}", e.key);
            for d in e.defs {
                assert!(d.zh.chars().any(is_han), "层中文名没汉字 {} / {}", e.key, d.zh);
                assert!(!d.zh.chars().any(|c| c.is_ascii_alphanumeric()), "层中文名含英文/数字 {} / {}", e.key, d.zh);
                assert!(!d.en.chars().any(|c| is_han(c) || is_kana(c)), "层英文名含汉字 {} / {}", e.key, d.en);
                assert_eq!(d.display(false), d.zh);
                assert_eq!(d.display(true), d.en);
            }
            if e.sheet.is_some() {
                assert_eq!(e.defs[0].name, e.name);
                assert_eq!(e.defs[0].zh, e.zh);
                assert_eq!(e.defs[0].en, e.en);
            }
        }
        let by = |k: &str| &l.effects[l.index_of_key(k).unwrap()];
        assert_eq!(by("effekseer:Pierre02_130/FireBall").zh, "火球");
        assert_eq!(by("effekseer:Pierre02_130/FireBall").en, "Fire Ball");
        assert_eq!(by("effekseer:Pierre01_130/Flame").zh, "烈焰");
        assert_eq!(by("effekseer:Pierre01_130/Flame").en, "Flame");
        assert_eq!(by("pvfx:explosions/firework-burst").zh, "烟花绽放");
        assert_eq!(by("pixel:fx/explosion-fire-32-a").zh, "像素爆炸·火焰·三十二甲");
        let fl = by("effekseer:Pierre01_130/Flame");
        let lv = fl.defs.iter().find(|d| d.name == "FireVariation 10").unwrap();
        assert_eq!(lv.zh, "火焰变体·十");
        assert_eq!(lv.en, "Fire Variation 10");
    }

    #[test]
    fn s82_effect_count_hint_matches_built_library() {
        // 数 `"key":"` 的轻量提示必须与真正解析出来的外部特效数一致
        assert_eq!(effect_count_hint(), lib().effects.len());
    }
}
