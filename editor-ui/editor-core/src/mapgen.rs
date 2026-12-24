//! 地图生成（v0.79.0）：纯数据层的确定性高度图 / 地形色图生成器。
//!
//! - [`MapGenParams`]：种子、尺寸、风格、倍频、起伏、海平面；可 serde 落盘。
//! - [`generate`]：纯函数（同参数永远同结果，不依赖时间 / 线程 / 浮点环境差异可忽略），
//!   输出 0..1 高度图 [`MapData`]，可导出 RGBA 色图（水面 / 沙滩 / 草地 / 森林 / 岩石 / 雪 + 山体阴影）。
//! - 风格：岛屿 / 大陆 / 山脉 / 群岛；编辑器的「地图」页与 `--backend mapgen` 共用本模块。

use serde::{Deserialize, Serialize};

/// 地形风格。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapStyle {
    Island,
    Continents,
    Mountains,
    Archipelago,
}

impl MapStyle {
    pub const ALL: [MapStyle; 4] = [
        MapStyle::Island,
        MapStyle::Continents,
        MapStyle::Mountains,
        MapStyle::Archipelago,
    ];
    pub fn label(self) -> &'static str {
        match self {
            MapStyle::Island => "岛屿",
            MapStyle::Continents => "大陆",
            MapStyle::Mountains => "山脉",
            MapStyle::Archipelago => "群岛",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            MapStyle::Island => "island",
            MapStyle::Continents => "continents",
            MapStyle::Mountains => "mountains",
            MapStyle::Archipelago => "archipelago",
        }
    }
    pub fn from_key(k: &str) -> Option<Self> {
        match k.trim().to_ascii_lowercase().as_str() {
            "island" | "岛屿" => Some(MapStyle::Island),
            "continents" | "continent" | "大陆" => Some(MapStyle::Continents),
            "mountains" | "mountain" | "山脉" => Some(MapStyle::Mountains),
            "archipelago" | "群岛" => Some(MapStyle::Archipelago),
            _ => None,
        }
    }
}

/// 地图生成参数。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapGenParams {
    pub seed: u32,
    /// 边长（像素，正方形；16..=1024）。
    pub size: u32,
    pub style: MapStyle,
    /// 倍频层数（1..=8）。
    pub octaves: u32,
    /// 每层振幅衰减（0..=1，越大越粗糙）。
    pub roughness: f32,
    /// 海平面阈值（0..=1）。
    pub sea_level: f32,
}

impl Default for MapGenParams {
    fn default() -> Self {
        Self {
            seed: 20261224,
            size: 128,
            style: MapStyle::Island,
            octaves: 5,
            roughness: 0.52,
            sea_level: 0.38,
        }
    }
}

impl MapGenParams {
    /// 夹紧到安全范围，防止 0 尺寸 / 超大数组 / NaN。
    pub fn sanitized(mut self) -> Self {
        self.size = self.size.clamp(16, 1024);
        self.octaves = self.octaves.clamp(1, 8);
        if !self.roughness.is_finite() {
            self.roughness = 0.52;
        }
        self.roughness = self.roughness.clamp(0.0, 1.0);
        if !self.sea_level.is_finite() {
            self.sea_level = 0.38;
        }
        self.sea_level = self.sea_level.clamp(0.05, 0.95);
        self
    }
}

/// 生成结果：`w × h` 的 0..1 高度图（行优先，y 从上到下）。
#[derive(Clone, Debug)]
pub struct MapData {
    pub w: u32,
    pub h: u32,
    pub sea_level: f32,
    pub heights: Vec<f32>,
}

impl MapData {
    pub fn get(&self, x: u32, y: u32) -> f32 {
        if x >= self.w || y >= self.h {
            return 0.0;
        }
        self.heights[(y * self.w + x) as usize]
    }
    /// 高于海平面的像素占比（0..1）。
    pub fn land_ratio(&self) -> f32 {
        if self.heights.is_empty() {
            return 0.0;
        }
        let n = self.heights.iter().filter(|h| **h > self.sea_level).count();
        n as f32 / self.heights.len() as f32
    }
    /// (最低, 最高)。
    pub fn range(&self) -> (f32, f32) {
        self.heights
            .iter()
            .fold((1.0f32, 0.0f32), |(lo, hi), h| (lo.min(*h), hi.max(*h)))
    }
    /// 导出 RGBA 色图（`w * h * 4` 字节，alpha 恒 255）。
    pub fn rgba(&self) -> Vec<u8> {
        let mut out = vec![0u8; (self.w * self.h * 4) as usize];
        let sea = self.sea_level;
        for y in 0..self.h {
            for x in 0..self.w {
                let h = self.get(x, y);
                let (mut r, mut g, mut b) = if h < sea {
                    let t = (h / sea.max(1e-4)).clamp(0.0, 1.0);
                    lerp3((10.0, 26.0, 56.0), (48.0, 112.0, 166.0), t)
                } else if h < sea + 0.035 {
                    (212.0, 196.0, 138.0)
                } else {
                    let t = ((h - sea - 0.035) / (1.0 - sea - 0.035).max(1e-4)).clamp(0.0, 1.0);
                    if t < 0.10 {
                        lerp3((88.0, 146.0, 78.0), (58.0, 122.0, 66.0), t / 0.10)
                    } else if t < 0.42 {
                        lerp3((58.0, 122.0, 66.0), (38.0, 88.0, 52.0), (t - 0.10) / 0.32)
                    } else if t < 0.72 {
                        lerp3((38.0, 88.0, 52.0), (116.0, 108.0, 96.0), (t - 0.42) / 0.30)
                    } else {
                        lerp3((116.0, 108.0, 96.0), (242.0, 244.0, 250.0), (t - 0.72) / 0.28)
                    }
                };
                // 山体阴影：西北光，按横向 / 纵向坡度压暗或提亮（只作用在陆地）。
                if h >= sea + 0.035 {
                    let hl = self.get(x.saturating_sub(1), y);
                    let hr = self.get((x + 1).min(self.w - 1), y);
                    let hu = self.get(x, y.saturating_sub(1));
                    let hd = self.get(x, (y + 1).min(self.h - 1));
                    let shade = (1.0 + (hl - hr) * 2.6 + (hu - hd) * 2.6).clamp(0.72, 1.16);
                    r *= shade;
                    g *= shade;
                    b *= shade;
                }
                let i = ((y * self.w + x) * 4) as usize;
                out[i] = r.clamp(0.0, 255.0) as u8;
                out[i + 1] = g.clamp(0.0, 255.0) as u8;
                out[i + 2] = b.clamp(0.0, 255.0) as u8;
                out[i + 3] = 255;
            }
        }
        out
    }
}

fn lerp3(a: (f32, f32, f32), b: (f32, f32, f32), t: f32) -> (f32, f32, f32) {
    let t = t.clamp(0.0, 1.0);
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        a.2 + (b.2 - a.2) * t,
    )
}

fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

fn hash2(seed: u32, x: i32, y: i32) -> f32 {
    let mut n = seed.wrapping_add(0x9e37_79b9);
    n ^= (x as u32).wrapping_mul(0x85eb_ca6b);
    n = n.rotate_left(13);
    n ^= (y as u32).wrapping_mul(0xc2b2_ae35);
    n = hash_u32(n);
    n as f32 / u32::MAX as f32
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// 二维值噪声（平滑插值），范围 0..1。
fn value_noise(seed: u32, x: f32, y: f32) -> f32 {
    let xi = x.floor();
    let yi = y.floor();
    let tx = fade(x - xi);
    let ty = fade(y - yi);
    let (x0, y0) = (xi as i32, yi as i32);
    let a = hash2(seed, x0, y0);
    let b = hash2(seed, x0 + 1, y0);
    let c = hash2(seed, x0, y0 + 1);
    let d = hash2(seed, x0 + 1, y0 + 1);
    let ab = a + (b - a) * tx;
    let cd = c + (d - c) * tx;
    ab + (cd - ab) * ty
}

fn fbm(seed: u32, u: f32, v: f32, freq: f32, octaves: u32, roughness: f32) -> f32 {
    let mut amp = 1.0f32;
    let mut norm = 0.0f32;
    let mut sum = 0.0f32;
    let mut f = freq;
    for o in 0..octaves {
        let s = seed.wrapping_add(o.wrapping_mul(0x1b87_3593));
        sum += amp * value_noise(s, u * f + 17.3, v * f - 9.1);
        norm += amp;
        amp *= roughness;
        f *= 2.0;
    }
    if norm > 0.0 {
        sum / norm
    } else {
        0.0
    }
}

/// 脊状噪声（山脉用）：1 − |2n − 1| 的平方累加，越尖越像山脊。
fn ridged(seed: u32, u: f32, v: f32, freq: f32, octaves: u32, roughness: f32) -> f32 {
    let mut amp = 1.0f32;
    let mut norm = 0.0f32;
    let mut sum = 0.0f32;
    let mut f = freq;
    for o in 0..octaves {
        let s = seed.wrapping_add(o.wrapping_mul(0x27d4_eb2d));
        let n = value_noise(s, u * f + 3.7, v * f + 8.2);
        let r = 1.0 - (2.0 * n - 1.0).abs();
        sum += amp * r * r;
        norm += amp;
        amp *= roughness;
        f *= 2.0;
    }
    if norm > 0.0 {
        sum / norm
    } else {
        0.0
    }
}

/// 生成高度图（正方形 `size × size`，参数自动夹紧）。
pub fn generate(params: &MapGenParams) -> MapData {
    let p = params.sanitized();
    let n = p.size;
    let mut heights = vec![0.0f32; (n * n) as usize];
    for y in 0..n {
        let v = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
        for x in 0..n {
            let u = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let d = (u * u + v * v).sqrt();
            let h = match p.style {
                MapStyle::Island => {
                    let base = fbm(p.seed, u, v, 2.1, p.octaves, p.roughness);
                    let mask = (1.0 - d * 1.04).clamp(0.0, 1.0).powf(1.45);
                    (0.42 + base * 0.62) * mask
                }
                MapStyle::Continents => {
                    let base = fbm(p.seed, u + 0.3, v - 0.2, 1.35, p.octaves, p.roughness);
                    // 平滑对比：拉出大陆与海洋的层次
                    let t = ((base - 0.42) / 0.30).clamp(0.0, 1.0);
                    0.62 + (t - 0.5) * 0.78
                }
                MapStyle::Mountains => {
                    let r = ridged(p.seed, u, v, 1.7, p.octaves, p.roughness);
                    let base = fbm(p.seed, u, v, 1.1, p.octaves, p.roughness);
                    0.52 * r + 0.48 * base
                }
                MapStyle::Archipelago => {
                    let base = fbm(p.seed, u, v, 3.3, p.octaves, p.roughness);
                    let mask = (1.0 - d * 0.95).clamp(0.0, 1.0).powf(0.85);
                    base * mask * 1.18 + 0.06
                }
            };
            heights[(y * n + x) as usize] = h.clamp(0.0, 1.0);
        }
    }
    MapData {
        w: n,
        h: n,
        sea_level: p.sea_level,
        heights,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s82_mapgen_is_deterministic_and_seed_sensitive() {
        let p = MapGenParams {
            seed: 42,
            size: 64,
            style: MapStyle::Island,
            ..Default::default()
        };
        let a = generate(&p);
        let b = generate(&p);
        assert_eq!(a.heights, b.heights, "同参数必须逐像素一致");
        let c = generate(&MapGenParams { seed: 43, ..p });
        assert_ne!(a.heights, c.heights, "换种子应产出不同地形");
        assert_eq!(a.heights.len(), 64 * 64);
        let (lo, hi) = a.range();
        assert!(lo >= 0.0 && hi <= 1.0, "高度必须在 0..1：{lo}..{hi}");
    }

    #[test]
    fn s82_mapgen_styles_shape_and_rgba() {
        let sizes = 96;
        for style in MapStyle::ALL {
            let p = MapGenParams {
                seed: 7,
                size: sizes,
                style,
                ..Default::default()
            };
            let m = generate(&p);
            let land = m.land_ratio();
            assert!(
                (0.02..0.98).contains(&land),
                "{} 陆地占比应在合理范围，实际 {land}",
                style.label()
            );
            let rgba = m.rgba();
            assert_eq!(rgba.len() as u32, sizes * sizes * 4);
            assert!(rgba.chunks_exact(4).all(|px| px[3] == 255), "alpha 恒 255");
            // 海面以下像素偏蓝（B > R），陆地上的草地/山体不应全蓝
            let sea_px = (0..m.heights.len()).find(|&i| m.heights[i] < p.sea_level * 0.6);
            if let Some(i) = sea_px {
                assert!(rgba[i * 4 + 2] > rgba[i * 4], "深水应偏蓝");
            }
        }
        // 岛屿：中心高、四角低（径向遮罩生效）
        let isl = generate(&MapGenParams {
            seed: 99,
            size: 64,
            style: MapStyle::Island,
            ..Default::default()
        });
        assert!(isl.get(32, 32) > isl.get(0, 0) + 0.15);
        // 默认值与 key 互转
        assert_eq!(MapStyle::from_key("island"), Some(MapStyle::Island));
        assert_eq!(MapStyle::from_key("群岛"), Some(MapStyle::Archipelago));
        assert_eq!(MapStyle::from_key("nope"), None);
        // 参数夹紧
        let bad = MapGenParams {
            size: 4,
            octaves: 99,
            roughness: f32::NAN,
            sea_level: -3.0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(bad.size, 16);
        assert_eq!(bad.octaves, 8);
        assert!(bad.roughness.is_finite());
        assert!(bad.sea_level >= 0.05);
    }
}