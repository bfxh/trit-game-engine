//! v0.95.0 天气渲染通道：在 HDR 光栅化之后、后处理之前执行（纯 CPU，读取已有深度 / 法线缓冲）。
//!
//! 管线（每条行带一个线程，`std::thread::scope` 拆分 HDR 行带，8 线程并行）：
//! 1) 逐像素天气合成（几何像素）：云量调色（去饱和 + 冷色 + 压暗）→ 迎雪面积雪（用物理积雪层
//!    `SnowField::sample_cm` 抽样厚薄 + 法线朝上程度 + 积雪量）→ 雨湿（压暗 + 掠射反光 + 积水洼
//!    反射天空 + 雨滴涟漪）→ 按 `能见度` 做指数距离雾化 → 白蒙程度叠加白雾。
//! 2) 天空像素：程序化阴云 / 暴雨云底（值噪声 fbm 随阵风平移）/ 暴风雪白蒙。
//! 3) 3D 降水粒子：雨丝（中景密雨 + 近景粗雨帘）/ 雪片 / 暴风雪斜向吹雪，按相机投影 + 逐像素深度测试。
//! 4) 地面雨滴涟漪：落地水圈的扩散环 + 撞击水花点（透视椭圆，逐像素深度测试）。
//! 5) 暴风雪屏幕空间阵风条纹：低透明度高速白线叠加白蒙。
//!
//! 物理输入全部来自 `WeatherFrame`（温度 / 相态 / 降水率 / 阵风 / 能见度 / 积雪层）；默认晴帧不会调用本模块。

use crate::weather::WeatherFrame;

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if (e1 - e0).abs() < 1e-6 {
        return if x >= e1 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn norm3(a: [f32; 3]) -> [f32; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-9);
    [a[0] / l, a[1] / l, a[2] / l]
}

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}

#[inline]
fn hash01(i: u32, seed: u32) -> f32 {
    (hash_u32(i.wrapping_mul(0x9E37_79B9) ^ seed) >> 8) as f32 / 16_777_216.0
}

#[inline]
fn hash2i(x: i32, y: i32, seed: u32) -> f32 {
    let h = (x as u32)
        .wrapping_mul(0x9E37_79B9)
        ^ (y as u32).wrapping_mul(0x85EB_CA6B)
        ^ seed;
    (hash_u32(h) >> 8) as f32 / 16_777_216.0
}

fn noise2(x: f32, y: f32, seed: u32) -> f32 {
    let ix = x.floor();
    let iy = y.floor();
    let fx = x - ix;
    let fy = y - iy;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let (ix, iy) = (ix as i32, iy as i32);
    let a = hash2i(ix, iy, seed);
    let b = hash2i(ix + 1, iy, seed);
    let c = hash2i(ix, iy + 1, seed);
    let d = hash2i(ix + 1, iy + 1, seed);
    let top = a + (b - a) * sx;
    let bot = c + (d - c) * sx;
    top + (bot - top) * sy
}

fn fbm2(x: f32, y: f32, seed: u32) -> f32 {
    0.57 * noise2(x, y, seed)
        + 0.29 * noise2(x * 2.03 + 11.7, y * 2.03 - 4.1, seed ^ 0x9E37)
        + 0.14 * noise2(x * 4.11 - 7.3, y * 4.11 + 9.2, seed ^ 0x51ED)
}

/// 预测任意点在屏幕上的坐标与相机前向深度（mm）；不做视锥裁剪（只要求点在相机前方），
/// 供线段类粒子在屏幕边缘 / 视口外自然进出时使用，像素级裁剪由 `draw_line_band` 负责。
#[allow(clippy::too_many_arguments)]
fn project_point(
    pos_mm: [f32; 3],
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    w: f32,
    h: f32,
    tan_half: f32,
) -> Option<(f32, f32, f32)> {
    let rel = [
        pos_mm[0] - eye[0],
        pos_mm[1] - eye[1],
        pos_mm[2] - eye[2],
    ];
    let cz = dot3(rel, fwd);
    if cz <= 300.0 {
        return None;
    }
    let cx = dot3(rel, right);
    let cy = dot3(rel, up);
    let aspect = (w / h).max(0.05);
    let ndcx = cx / cz;
    let ndcy = cy / cz;
    let sx = ((ndcx / (tan_half * aspect)) * 0.5 + 0.5) * w;
    let sy = (0.5 - (ndcy / tan_half) * 0.5) * h;
    Some((sx, sy, cz))
}

/// 预测粒子屏幕坐标与相机前向深度（mm）；返回 None 表示在视锥外 / 相机后面（圆点 / 雪片用）。
#[allow(clippy::too_many_arguments)]
fn project_to_screen(
    pos_mm: [f32; 3],
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    w: f32,
    h: f32,
    tan_half: f32,
) -> Option<(f32, f32, f32)> {
    let rel = [
        pos_mm[0] - eye[0],
        pos_mm[1] - eye[1],
        pos_mm[2] - eye[2],
    ];
    let cz = dot3(rel, fwd);
    if cz <= 300.0 {
        return None;
    }
    let cx = dot3(rel, right);
    let cy = dot3(rel, up);
    let aspect = (w / h).max(0.05);
    let ndcx = cx / cz;
    let ndcy = cy / cz;
    if ndcx.abs() > tan_half * aspect * 1.06 || ndcy.abs() > tan_half * 1.06 {
        return None;
    }
    let sx = ((ndcx / (tan_half * aspect)) * 0.5 + 0.5) * w;
    let sy = (0.5 - (ndcy / tan_half) * 0.5) * h;
    Some((sx, sy, cz))
}

/// 逐像素深度测试（scene depth 存 1/z，z 为相机前向 mm）；场景几何比粒子更近就遮挡。
#[inline]
fn occluded(depth: &[f32], idx: usize, cz: f32) -> bool {
    let inv = depth[idx];
    inv > 0.0 && (1.0 / inv) < cz - 220.0
}

/// 往行带内混一个像素：`y` 是整帧行号，只有落在 [y_lo, y_hi) 的像素才写入本线程的 HDR 分片。
#[allow(clippy::too_many_arguments)]
#[inline]
fn blend_band(
    hb: &mut [f32],
    w: usize,
    y_lo: usize,
    y_hi: usize,
    x: i32,
    y: i32,
    col: [f32; 3],
    a: f32,
) {
    if a <= 0.001 || x < 0 || x >= w as i32 || y < y_lo as i32 || y >= y_hi as i32 {
        return;
    }
    let rr = y as usize - y_lo;
    let o = (rr * w + x as usize) * 3;
    let a = a.clamp(0.0, 1.0);
    for k in 0..3 {
        hb[o + k] = hb[o + k] * (1.0 - a) + col[k] * a;
    }
}

/// 行带内的圆形光点（雪片 / 水花点）。
#[allow(clippy::too_many_arguments)]
fn draw_flake_band(
    hb: &mut [f32],
    depth: &[f32],
    w: usize,
    y_lo: usize,
    y_hi: usize,
    cx: f32,
    cy: f32,
    cz: f32,
    radius: f32,
    col: [f32; 3],
    alpha: f32,
) {
    let r = radius.max(0.6);
    let x0 = (cx - r).floor() as i32;
    let x1 = (cx + r).ceil() as i32;
    let y0 = (cy - r).floor() as i32;
    let y1 = (cy + r).ceil() as i32;
    if y1 < y_lo as i32 || y0 >= y_hi as i32 {
        return;
    }
    let r2 = r * r;
    let ry0 = y0.max(y_lo as i32);
    let ry1 = y1.min(y_hi as i32 - 1);
    for y in ry0..=ry1 {
        for x in x0..=x1 {
            if x < 0 || x >= w as i32 {
                continue;
            }
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let d2 = dx * dx + dy * dy;
            if d2 > r2 {
                continue;
            }
            let idx = y as usize * w + x as usize;
            if occluded(depth, idx, cz) {
                continue;
            }
            let k = 1.0 - d2 / r2;
            blend_band(hb, w, y_lo, y_hi, x, y, col, alpha * k);
        }
    }
}

/// 行带内的屏幕空间线段（雨丝 / 吹雪 / 水面涟漪）：按主轴步进、逐像素深度测试。
/// `taper=true` 时尾端淡、头端亮（下落方向拖尾）；`thick > 0` 时向右加宽一列（近景粗雨条）；
/// `thick < 0` 为细线（只写主行，水面涟漪用）；`surface_only=true` 时要求像素深度就是该线段所在的真实表面
/// （不接受天空 / 近处遮挡 / 远处背景）。
#[allow(clippy::too_many_arguments)]
fn draw_line_band(
    hb: &mut [f32],
    depth: &[f32],
    w: usize,
    y_lo: usize,
    y_hi: usize,
    p0: (f32, f32),
    cz0: f32,
    p1: (f32, f32),
    cz1: f32,
    col: [f32; 3],
    alpha: f32,
    taper: bool,
    thick: f32,
    surface_only: bool,
) {
    let min_y = p0.1.min(p1.1).floor() as i32;
    let max_y = p0.1.max(p1.1).ceil() as i32;
    if max_y < y_lo as i32 || min_y >= y_hi as i32 {
        return;
    }
    let dx = p1.0 - p0.0;
    let dy = p1.1 - p0.1;
    let steps = dx.abs().max(dy.abs()).ceil().max(1.0);
    if steps > 2048.0 {
        return;
    }
    let steps = steps as usize;
    let a = alpha / (1.0 + steps as f32 * 0.006);
    let thin = thick < 0.0;
    let main_scale = if thin { 1.0 } else { 1.25 };
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let xf = p0.0 + dx * t;
        let yf = p0.1 + dy * t;
        let ix = xf.floor() as i32;
        let iy = yf.floor() as i32;
        if ix < 0 || ix >= w as i32 || iy < y_lo as i32 || iy >= y_hi as i32 {
            continue;
        }
        let idx = iy as usize * w + ix as usize;
        let cz = lerp(cz0, cz1, t);
        if surface_only {
            let inv = depth[idx];
            if inv <= 0.0 {
                continue;
            }
            let z = 1.0 / inv;
            if z < cz - 450.0 || z > cz + 1400.0 {
                continue;
            }
        } else if occluded(depth, idx, cz) {
            continue;
        }
        let tb = if taper { 0.40 + 0.60 * t } else { 1.0 };
        blend_band(hb, w, y_lo, y_hi, ix, iy, col, a * tb * main_scale);
        if !thin {
            blend_band(hb, w, y_lo, y_hi, ix, iy + 1, col, a * tb * 0.50);
            if thick > 0.0 {
                blend_band(hb, w, y_lo, y_hi, ix + 1, iy, col, a * tb * thick);
            }
        }
    }
}

/// 环绕到 `[-half, half)`。
#[inline]
fn wrap_centered(v: f32, center: f32, half: f32) -> f32 {
    let span = half * 2.0;
    let mut d = (v - center + half) % span;
    if d < 0.0 {
        d += span;
    }
    center + d - half
}

/// v0.95.0 天气主通道（8 线程行带并行）。`hdr` = 线性 HDR 长度 w*h*3；`depth` = 1/z（z 为相机前向 mm）；
/// `normals` = 相机基下的视空间法线（与 SSAO / SSR 同一份）；
/// `sky_prefilled` = 天空是否已由 HDRI 预填（false 时背景 HDR 是纯黑，天空直接全量写天气云色，
/// 并在后处理里作为不透明背景使用，否则 `bg` 程序化渐变会把天气天空盖掉）。
#[allow(clippy::too_many_arguments)]
pub fn apply_weather(
    hdr: &mut [f32],
    depth: &[f32],
    normals: &[f32],
    w: u32,
    h: u32,
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    tan_half: f32,
    frame: &WeatherFrame,
    sky_prefilled: bool,
) {
    if !frame.active() {
        return;
    }
    let wu = w as usize;
    let hu = h as usize;
    let n = wu * hu;
    if n == 0 || hdr.len() < n * 3 || depth.len() < n || normals.len() < n * 3 {
        return;
    }
    let wf = wu as f32;
    let hf = hu as f32;
    let aspect = (wf / hf).max(0.05);
    let cloud = frame.cloud_cover.clamp(0.0, 1.0);
    let whiteout = frame.whiteout.clamp(0.0, 1.0);
    let snow_cover = frame.snow_cover.clamp(0.0, 1.0);
    let wetness = frame.wetness.clamp(0.0, 1.0);
    let fog = frame.fog_color;
    let inv_vis = 1.0 / frame.visibility_m.max(1.0);
    let time_s = frame.time_s.max(0.0);
    let wind_x = frame.wind_dir[0] * frame.wind_mps;
    let wind_z = frame.wind_dir[1] * frame.wind_mps;
    let wind_speed = (wind_x * wind_x + wind_z * wind_z).sqrt();
    // 降雨量因子（按 20 mm/h 归一，0..1.5）：驱动暴雨云压暗、雨丝密度与地面涟漪。
    let rain_amt = (frame.rain_mm_h / 20.0).clamp(0.0, 1.5);
    let heavy = (rain_amt / 1.5).clamp(0.0, 1.0);
    // 雨量基准：默认雨预设（9 mm/h → rain_amt 0.45）记为 1.0。
    let rain_k = (rain_amt / 0.45).clamp(0.0, 2.0);

    // 天气天空基色：阴天 = 冷灰蓝，暴风雪 = 更亮的风暴灰蓝（比雾色亮一档，白雪花才能显出来）；
    // 雨天整体向深铅蓝暴雨云（线性 HDR 0.10–0.19，经 ACES 后是沉下来的暗灰蓝）混合，雨越大越沉。
    let overcast_sky = [0.38, 0.42, 0.50];
    let storm_sky = [0.46, 0.51, 0.60];
    let base_sky = mix3(overcast_sky, storm_sky, whiteout.powf(0.8));
    let dark_sky = [0.060, 0.075, 0.105];
    let mut sky_base = mix3(base_sky, dark_sky, (0.94 * rain_k).clamp(0.0, 0.96));
    let deep = (rain_k - 1.0).clamp(0.0, 1.0) * 0.12;
    sky_base = [
        sky_base[0] * (1.0 - deep),
        sky_base[1] * (1.0 - deep),
        sky_base[2] * (1.0 - deep),
    ];
    let snow_tint = 0.82 - 0.08 * cloud + 0.10 * whiteout;
    let snow_col = [1.02 * snow_tint, 1.05 * snow_tint, 1.12 * snow_tint];
    let cloud_seed = 0x00C1_0D94u32;

    // ── 粒子 / 场景预计算（所有行带共享，只读） ─────────────────────
    let eye_m = [eye[0] / 1000.0, eye[1] / 1000.0, eye[2] / 1000.0];
    let fwd_n = norm3(fwd);
    let center = [
        eye_m[0] + fwd_n[0] * 28.0,
        0.0,
        eye_m[2] + fwd_n[2] * 28.0,
    ];
    let half_x = 30.0f32;
    let half_z = 30.0f32;
    let top_y = 20.0f32;
    let focal_px = wf / (2.0 * tan_half * aspect).max(1e-4);
    let snow_len = frame.snow_mm_h;
    let rain_len = frame.rain_mm_h;

    let snow_count = if snow_len > 0.05 {
        (2900.0 * (snow_len / 20.0).clamp(0.28, 1.3)).round() as u32
    } else {
        0
    };
    let rain_count = if rain_len > 0.05 {
        (2300.0 * rain_amt.clamp(0.25, 1.5)).round() as u32
    } else {
        0
    };
    let near_rain_count = if rain_len > 0.05 {
        (300.0 * rain_amt.clamp(0.25, 1.5)).round() as u32
    } else {
        0
    };
    let splash_count = if rain_len > 0.05 && wetness > 0.05 {
        (340.0 * rain_amt.clamp(0.25, 1.5)).round() as u32
    } else {
        0
    };
    let blizzard_streaks = wind_speed > 9.0 && snow_len > 0.05;

    // 每个行带一个线程：逐像素合成 + 全部粒子 / 条纹（只画落在本行带内的像素）。
    let threads = std::thread::available_parallelism()
        .map(|t| t.get())
        .unwrap_or(4)
        .clamp(1, 8)
        .min(hu)
        .max(1);
    let band_rows = (hu + threads - 1) / threads;
    let depth_all: &[f32] = depth;
    let normals_all: &[f32] = normals;
    let frame_ref = frame;

    std::thread::scope(|scope| {
        for (bi, hb) in hdr.chunks_mut(band_rows * wu * 3).enumerate() {
            let y_lo = bi * band_rows;
            if y_lo >= hu {
                continue;
            }
            let rows = (hb.len() / (wu * 3)).min(hu - y_lo);
            if rows == 0 {
                continue;
            }
            let y_hi = y_lo + rows;
            scope.spawn(move || {
                // ══ 1) 逐像素天气合成（天空 / 几何） ═════════════════════
                for r in 0..rows {
                    let y = y_lo + r;
                    let v = (y as f32 + 0.5) / hf;
                    let ndcy = (1.0 - 2.0 * v) * tan_half;
                    let row_o = r * wu * 3;
                    for x in 0..wu {
                        let i = y * wu + x;
                        let o = row_o + x * 3;
                        let u = (x as f32 + 0.5) / wf;
                        let ndcx = (u * 2.0 - 1.0) * tan_half * aspect;
                        let ray = [
                            right[0] * ndcx + up[0] * ndcy + fwd[0],
                            right[1] * ndcx + up[1] * ndcy + fwd[1],
                            right[2] * ndcx + up[2] * ndcy + fwd[2],
                        ];
                        let d = depth_all[i];
                        if d <= 0.0 {
                            // 天空：阴云 fbm（随阵风平移）+ 暴雨翻涌云底 + 暴风雪白蒙。
                            if cloud > 0.02 {
                                let dir = norm3(ray);
                                let horizon_k = 1.0 / (dir[1].abs() + 0.16);
                                let uu = dir[0] * horizon_k * 1.35 + time_s * wind_x * 0.012;
                                let vv = dir[2] * horizon_k * 1.35 + time_s * wind_z * 0.012;
                                let cl = fbm2(uu, vv, cloud_seed);
                                let boil = if heavy > 0.01 {
                                    let cl2 = noise2(
                                        uu * 2.6 + time_s * wind_x * 0.03,
                                        vv * 2.6 + 7.0,
                                        cloud_seed ^ 0x77A1,
                                    );
                                    ((cl - 0.5) * 0.60 + (cl2 - 0.5) * 0.26) * heavy
                                } else {
                                    0.0
                                };
                                let shade = (0.72 + 0.42 * cl + boil).clamp(0.30, 1.30);
                                let c = [
                                    sky_base[0] * shade,
                                    sky_base[1] * shade,
                                    sky_base[2] * shade,
                                ];
                                // 地平线附近稍亮，天顶稍暗（阴天散射）。
                                let hz = (1.0 - dir[1].clamp(0.0, 1.0)).powf(2.0);
                                let c = mix3(c, fog, hz * 0.35);
                                let w_sky = if rain_amt > 0.05 {
                                    // 下雨：整片换成程序化暴雨云，完全盖掉 HDRI 的太阳亮斑。
                                    1.0
                                } else if !sky_prefilled {
                                    // 天空没有 HDRI 底（纯黑背景）：全量写程序化阴云 / 雪云。
                                    1.0
                                } else {
                                    (cloud * 0.94).clamp(0.0, 1.0)
                                };
                                for k in 0..3 {
                                    hb[o + k] = lerp(hb[o + k], c[k], w_sky);
                                }
                            }
                            if whiteout > 0.01 {
                                let veil = (whiteout * 0.72).clamp(0.0, 0.95);
                                for k in 0..3 {
                                    hb[o + k] = lerp(hb[o + k], fog[k], veil);
                                }
                            }
                            continue;
                        }
                        // 几何像素：重建世界位置 / 法线。
                        let z_mm = 1.0 / d;
                        let ray_len = (ray[0] * ray[0] + ray[1] * ray[1] + ray[2] * ray[2]).sqrt();
                        let dist_m = z_mm * ray_len / 1000.0;
                        let dist_k = z_mm / 1000.0;
                        let wx = eye_m[0] + ray[0] * dist_k;
                        let wz = eye_m[2] + ray[2] * dist_k;
                        let no = i * 3;
                        let ns = [normals_all[no], normals_all[no + 1], normals_all[no + 2]];
                        let nl = (ns[0] * ns[0] + ns[1] * ns[1] + ns[2] * ns[2]).sqrt();
                        let nw = if nl > 0.25 {
                            norm3([
                                (right[0] * ns[0] + up[0] * ns[1] + fwd[0] * ns[2]) / nl,
                                (right[1] * ns[0] + up[1] * ns[1] + fwd[1] * ns[2]) / nl,
                                (right[2] * ns[0] + up[2] * ns[1] + fwd[2] * ns[2]) / nl,
                            ])
                        } else {
                            [0.0, 1.0, 0.0]
                        };
                        let mut c = [hb[o], hb[o + 1], hb[o + 2]];

                        // (a) 云量调色：去饱和、偏冷、压暗（迎雪 / 雨湿之前做，保证积雪是中性亮白）。
                        if cloud > 0.02 {
                            let lum = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
                            let cool = [lum * 0.86, lum * 0.94, lum * 1.07];
                            let grade = (cloud * 0.42).clamp(0.0, 0.55);
                            c = mix3(c, cool, grade);
                            let dim = 1.0 - 0.30 * cloud * (0.55 + 0.45 * (1.0 - whiteout));
                            let rain_dim = 1.0
                                - 0.42
                                    * rain_k.min(1.4)
                                    * (0.55 + 0.45 * (1.0 - whiteout));
                            let dim = dim * rain_dim;
                            c = [c[0] * dim, c[1] * dim, c[2] * dim];
                        }

                        // (b) 迎雪面积雪：法线朝上 + 物理积雪层厚薄 + 总积雪量。
                        if snow_cover > 0.002 && nw[1] > 0.10 {
                            let up_facing = smoothstep(0.10, 0.72, nw[1]);
                            if up_facing > 0.001 {
                                let depth_cm = frame_ref.snow_field.sample_cm(wx, wz);
                                let max_cm = frame_ref.snow_field.max_cm.max(0.01);
                                let map = (depth_cm / max_cm).clamp(0.0, 1.0);
                                // 有雪的地方厚薄不均，边缘薄雪透出底层材质；被风吹薄的列也能微微见底。
                                let patch =
                                    (0.50 + 0.50 * map) * smoothstep(0.15, 1.6, depth_cm).max(0.28);
                                let w_snow = (snow_cover * up_facing * patch * 0.94).clamp(0.0, 0.94);
                                c = mix3(c, snow_col, w_snow);
                            }
                        }

                        // (c) 雨湿：迎水面压暗 + 掠射角天空反光 + 积水洼 + 雨滴涟漪高光。
                        if wetness > 0.01 {
                            let up_facing = smoothstep(0.22, 0.80, nw[1]);
                            // 侧壁淋湿轻微压暗（冷调）。
                            let side_wet = wetness * (1.0 - up_facing) * 0.16;
                            if side_wet > 0.002 {
                                c = [
                                    c[0] * (1.0 - side_wet * 0.75),
                                    c[1] * (1.0 - side_wet * 0.68),
                                    c[2] * (1.0 - side_wet * 0.58),
                                ];
                            }
                            if nw[1] > 0.22 {
                                let pn = noise2(wx * 0.35, wz * 0.35, 0x00A1_7E5D);
                                let wet = (wetness * up_facing * (0.68 + 0.32 * pn)).clamp(0.0, 1.0);
                                let dark = [c[0] * 0.34, c[1] * 0.37, c[2] * 0.43];
                                c = mix3(c, dark, wet * 0.94);
                                // 简化 Fresnel：视线越贴地（掠射）反射越强。
                                let vdir = norm3(ray);
                                let ndv = (-vdir[1]).abs().clamp(0.0, 1.0);
                                let fres = (1.0 - ndv).powf(2.0);
                                // 反射的是头顶这片天（暴雨时是铅蓝灰，比湿透的暗地面亮一档，积水才看得出来）。
                                let refl_col = [
                                    sky_base[0] * 1.55 + 0.020,
                                    sky_base[1] * 1.55 + 0.024,
                                    sky_base[2] * 1.55 + 0.032,
                                ];
                                // 湿地薄水膜：冷色天空反光。
                                let film = (wet * (0.07 + 0.24 * fres)).clamp(0.0, 0.42);
                                c = mix3(c, refl_col, film);
                                // 积水洼：平滑噪声圈出成片水面，反射天空色 + 动态涟漪闪点。
                                let puddle_n =
                                    noise2(wx * 0.13 + 1.7, wz * 0.13 - 0.9, 0x00B7_11E2);
                                let puddle =
                                    smoothstep(0.50, 0.70, puddle_n) * wetness * up_facing;
                                if puddle > 0.002 {
                                    // 涟漪只给近处湿地用：60 m 外地面的像素足迹比噪声波长还大，会混叠成白噪点。
                                    let near_rip = (1.0 - dist_m / 22.0).clamp(0.0, 1.0);
                                    let ripple = if near_rip > 0.01 {
                                        let ra = noise2(
                                            wx * 3.4 + time_s * 1.9,
                                            wz * 3.4 - time_s * 2.2,
                                            0x00D2_91A4,
                                        );
                                        let rb = noise2(
                                            wx * 3.4 - time_s * 1.9 + 5.3,
                                            wz * 3.4 + time_s * 2.2,
                                            0x00D2_91B5,
                                        );
                                        smoothstep(0.60, 0.78, ra)
                                            .max(smoothstep(0.60, 0.78, rb))
                                            * near_rip
                                    } else {
                                        0.0
                                    };
                                    let p_refl =
                                        (0.42 + 0.30 * fres + 0.24 * ripple).clamp(0.0, 0.90);
                                    c = mix3(c, refl_col, (puddle * p_refl).clamp(0.0, 0.82));
                                    let hl = ripple * puddle * 0.22;
                                    c = [
                                        c[0] * (1.0 - hl) + 0.95 * hl,
                                        c[1] * (1.0 - hl) + 1.02 * hl,
                                        c[2] * (1.0 - hl) + 1.12 * hl,
                                    ];
                                }
                            }
                        }

                        // (d) 按能见度做指数雾化（几何像素）+ 暴风雪白蒙。
                        let ext = 1.0 - (-dist_m * inv_vis).exp();
                        let haze = (ext * 0.92).clamp(0.0, 0.96);
                        c = mix3(c, fog, haze);
                        if whiteout > 0.01 {
                            let veil = (whiteout * (0.10 + 0.10 * (1.0 - v))).clamp(0.0, 0.32);
                            c = mix3(c, fog, veil);
                        }
                        hb[o] = c[0];
                        hb[o + 1] = c[1];
                        hb[o + 2] = c[2];
                    }
                }

                // ══ 2) 3D 降雪粒子（雪片 / 暴风雪斜向吹雪） ═══════════════
                for i in 0..snow_count {
                    let r1 = hash01(i, 0x51A0_0001);
                    let r2 = hash01(i, 0x51A0_0002);
                    let r3 = hash01(i, 0x51A0_0003);
                    let r4 = hash01(i, 0x51A0_0004);
                    let bx = (r1 * 2.0 - 1.0) * half_x;
                    let bz = (r2 * 2.0 - 1.0) * half_z;
                    let fall = 1.25 + r3 * 1.0;
                    let drift_scale = 0.55 + 0.45 * r4;
                    let flutter = 0.35 + 0.25 * r4;
                    let phase = r4 * core::f32::consts::TAU;
                    let x = wrap_centered(
                        center[0]
                            + bx
                            + wind_x * drift_scale * time_s
                            + (time_s * 1.6 + phase).sin() * flutter,
                        center[0],
                        half_x,
                    );
                    let z = wrap_centered(
                        center[2]
                            + bz
                            + wind_z * drift_scale * time_s
                            + (time_s * 1.3 + phase).cos() * flutter,
                        center[2],
                        half_z,
                    );
                    let mut y = top_y - (r2 * top_y + fall * time_s) % top_y;
                    if y < 0.0 {
                        y += top_y;
                    }
                    let vel = [
                        wind_x * drift_scale + (time_s * 1.6 + phase).cos() * flutter * 1.6,
                        -fall,
                        wind_z * drift_scale + -(time_s * 1.3 + phase).sin() * flutter * 1.3,
                    ];
                    // 暴风雪 / 大风时带拖尾长度，普通降雪是圆点。
                    let exposure = if blizzard_streaks { 0.045 } else { 0.0 };
                    let pos_m = [x, y, z];
                    let pos_mm = [x * 1000.0, y * 1000.0, z * 1000.0];
                    let Some((sx, sy, cz)) =
                        project_to_screen(pos_mm, eye, right, up, fwd, wf, hf, tan_half)
                    else {
                        continue;
                    };
                    let dist = (cz / 1000.0).max(0.5);
                    let radius = (0.075 / dist * focal_px).clamp(0.7, 3.6);
                    let col = [1.00 + 0.22 * r1, 1.04 + 0.22 * r1, 1.14 + 0.24 * r1];
                    let alpha = (0.42 + 0.45 * r3) * (0.72 + 0.28 * (1.0 - whiteout));
                    if exposure > 0.0 {
                        let prev_mm = [
                            (pos_m[0] - vel[0] * exposure) * 1000.0,
                            (pos_m[1] - vel[1] * exposure) * 1000.0,
                            (pos_m[2] - vel[2] * exposure) * 1000.0,
                        ];
                        if let Some((px, py, pcz)) =
                            project_to_screen(prev_mm, eye, right, up, fwd, wf, hf, tan_half)
                        {
                            draw_line_band(
                                hb,
                                depth_all,
                                wu,
                                y_lo,
                                y_hi,
                                (px, py),
                                pcz,
                                (sx, sy),
                                cz,
                                col,
                                alpha * 0.82,
                                true,
                                0.0,
                                false,
                            );
                            continue;
                        }
                    }
                    draw_flake_band(hb, depth_all, wu, y_lo, y_hi, sx, sy, cz, radius, col, alpha);
                }

                // ══ 3) 3D 雨丝（中景密雨 + 近景粗雨帘） ═══════════════════
                // 中景密雨：在相机视锥体积内均匀撒点（按 dm³ 取立方根 → 屏幕上的雨丝密度处处均匀，
                // 不会像世界立方体那样全部堆在远边界 / 地平线附近）。
                for i in 0..rain_count {
                    let r1 = hash01(i, 0x7A11_0001);
                    let r2 = hash01(i, 0x7A11_0002);
                    let r3 = hash01(i, 0x7A11_0003);
                    let r4 = hash01(i, 0x7A11_0004);
                    let r5 = hash01(i, 0x7A11_0005);
                    let dmin = 5.0f32;
                    let dmax = 48.0f32;
                    let dm = (dmin * dmin * dmin
                        + r4 * (dmax * dmax * dmax - dmin * dmin * dmin))
                        .cbrt();
                    let half_w = tan_half * aspect * dm;
                    let half_h = tan_half * dm;
                    let lat = (r1 * 2.0 - 1.0) * half_w * 1.04;
                    let fall = 8.5 + r3 * 4.5;
                    let span = half_h * 2.0;
                    let ly0 = (r2 * 2.0 - 1.0) * half_h;
                    let ly = ((ly0 - (fall * time_s) % span + half_h) % span + span) % span
                        - half_h;
                    // 风把雨丝斜吹：横向漂移与高度成比例。
                    let wind_lat = wind_x * right[0] + wind_z * right[2];
                    let lat_d = lat + wind_lat * ly * 0.10;
                    // 运动拖尾：快门 0.045–0.065 s，落速 8.5–13 m/s → 0.4–0.85 m 长的斜雨丝。
                    let exposure = 0.045 + 0.020 * r5;
                    let vel = [wind_x * 0.6, -fall, wind_z * 0.6];
                    let head_m = [
                        eye_m[0] + fwd[0] * dm + right[0] * lat_d + up[0] * ly,
                        eye_m[1] + fwd[1] * dm + right[1] * lat_d + up[1] * ly,
                        eye_m[2] + fwd[2] * dm + right[2] * lat_d + up[2] * ly,
                    ];
                    let head_mm = [
                        head_m[0] * 1000.0,
                        head_m[1] * 1000.0,
                        head_m[2] * 1000.0,
                    ];
                    let tail_mm = [
                        (head_m[0] - vel[0] * exposure) * 1000.0,
                        (head_m[1] - vel[1] * exposure) * 1000.0,
                        (head_m[2] - vel[2] * exposure) * 1000.0,
                    ];
                    let Some((ex, ey, ecz)) =
                        project_point(head_mm, eye, right, up, fwd, wf, hf, tan_half)
                    else {
                        continue;
                    };
                    let Some((sx, sy, cz)) =
                        project_point(tail_mm, eye, right, up, fwd, wf, hf, tan_half)
                    else {
                        continue;
                    };
                    // 上 / 下边缘 18% 行程渐隐（环绕时看不见跳变）；最远 34–48 m 渐隐出雨体积。
                    let edge_fade = ((half_h - ly.abs()) / (half_h * 0.18).max(1e-3)).clamp(0.0, 1.0);
                    let far_fade = (1.0 - ((dm - 34.0) / 14.0).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                    let col = [0.64 + 0.16 * r1, 0.73 + 0.16 * r1, 0.88 + 0.15 * r1];
                    let alpha = (0.20 + 0.24 * r5)
                        * (0.55 + 0.45 * (1.0 - whiteout))
                        * edge_fade
                        * far_fade;
                    draw_line_band(
                        hb,
                        depth_all,
                        wu,
                        y_lo,
                        y_hi,
                        (sx, sy),
                        cz,
                        (ex, ey),
                        ecz,
                        col,
                        alpha,
                        true,
                        0.0,
                        false,
                    );
                }
                // 近景雨帘：贴着相机视锥内 1.8–10 m 落下的大雨条（粗、亮、长，制造扑面感）。
                for i in 0..near_rain_count {
                    let r1 = hash01(i, 0x7A22_0001);
                    let r2 = hash01(i, 0x7A22_0002);
                    let r3 = hash01(i, 0x7A22_0003);
                    let r4 = hash01(i, 0x7A22_0004);
                    let r5 = hash01(i, 0x7A22_0005);
                    let dm = 2.4 + r4 * r4 * 7.6;
                    let half_w = tan_half * aspect * dm;
                    let half_h = tan_half * dm;
                    let lat = (r1 * 2.0 - 1.0) * half_w * 1.05;
                    let fall = 9.0 + r5 * 4.0;
                    let cycle = half_h * 2.2;
                    let tt = (r2 * cycle + fall * time_s) % cycle;
                    let local_y = half_h * 1.1 - tt;
                    // 风把雨条斜吹：横向漂移与下落高度成比例。
                    let wind_lat = wind_x * right[0] + wind_z * right[2];
                    let lat_d = lat + wind_lat * local_y * 0.10;
                    // 近景快门更短（1/55 s 左右）：贴脸雨滴是短促的斜线，不是一整根白棍。
                    let exposure = 0.018 + 0.006 * r3;
                    let vel = [wind_x * 0.5, -fall, wind_z * 0.5];
                    let head_m = [
                        eye_m[0] + fwd[0] * dm + right[0] * lat_d + up[0] * local_y,
                        eye_m[1] + fwd[1] * dm + right[1] * lat_d + up[1] * local_y,
                        eye_m[2] + fwd[2] * dm + right[2] * lat_d + up[2] * local_y,
                    ];
                    let head_mm = [
                        head_m[0] * 1000.0,
                        head_m[1] * 1000.0,
                        head_m[2] * 1000.0,
                    ];
                    let tail_mm = [
                        (head_m[0] - vel[0] * exposure) * 1000.0,
                        (head_m[1] - vel[1] * exposure) * 1000.0,
                        (head_m[2] - vel[2] * exposure) * 1000.0,
                    ];
                    let Some((ex, ey, ecz)) =
                        project_point(head_mm, eye, right, up, fwd, wf, hf, tan_half)
                    else {
                        continue;
                    };
                    let Some((sx, sy, cz)) =
                        project_point(tail_mm, eye, right, up, fwd, wf, hf, tan_half)
                    else {
                        continue;
                    };
                    let col = [
                        0.66 + 0.12 * r5,
                        0.76 + 0.12 * r5,
                        0.92 + 0.10 * r5,
                    ];
                    let alpha = (0.15 + 0.15 * r2) * (0.60 + 0.40 * (1.0 - whiteout));
                    draw_line_band(
                        hb,
                        depth_all,
                        wu,
                        y_lo,
                        y_hi,
                        (sx, sy),
                        cz,
                        (ex, ey),
                        ecz,
                        col,
                        alpha,
                        true,
                        0.34,
                        false,
                    );
                }

                // ══ 4) 地面雨滴涟漪（屏幕采样落点 → 读深度 / 法线重建表面点 → 透视水圈 + 水花点） ══
                // 落点从屏幕下半屏随机采样真实像素，只有朝上的表面（地板 / 台面）才生涟漪；
                // 水圈像素必须命中同一表面（surface_only），不会画到天空或悬空。
                let splash_col = [0.86, 0.94, 1.06];
                for k in 0..splash_count {
                    let r1 = hash01(k, 0x5B1A_0001);
                    let r2 = hash01(k, 0x5B1A_0002);
                    let r3 = hash01(k, 0x5B1A_0003);
                    let r4 = hash01(k, 0x5B1A_0004);
                    let r5 = hash01(k, 0x5B1A_0005);
                    let r6 = hash01(k, 0x5B1A_0006);
                    let sy_f = (0.30 + 0.70 * r2) * hf;
                    let sy_i = (sy_f.floor() as usize).min(hu - 1);
                    let sx_i = ((r1 * wf) as usize).min(wu - 1);
                    let idx0 = sy_i * wu + sx_i;
                    let sd = depth_all[idx0];
                    if sd <= 0.0 {
                        continue;
                    }
                    let no0 = idx0 * 3;
                    let nsx = normals_all[no0];
                    let nsy = normals_all[no0 + 1];
                    let nsz = normals_all[no0 + 2];
                    let nl = (nsx * nsx + nsy * nsy + nsz * nsz).sqrt();
                    if nl <= 0.25 {
                        continue;
                    }
                    let nw_y = (right[1] * nsx + up[1] * nsy + fwd[1] * nsz) / nl;
                    if nw_y < 0.55 {
                        continue;
                    }
                    let ndcx = (((sx_i as f32 + 0.5) / wf) * 2.0 - 1.0) * tan_half * aspect;
                    let ndcy = (1.0 - 2.0 * ((sy_i as f32 + 0.5) / hf)) * tan_half;
                    let ray0 = [
                        right[0] * ndcx + up[0] * ndcy + fwd[0],
                        right[1] * ndcx + up[1] * ndcy + fwd[1],
                        right[2] * ndcx + up[2] * ndcy + fwd[2],
                    ];
                    let dk = (1.0 / sd) / 1000.0;
                    let gx = eye_m[0] + ray0[0] * dk;
                    let gy = eye_m[1] + ray0[1] * dk;
                    let gz = eye_m[2] + ray0[2] * dk;
                    // 生命周期 0.40–0.80 s：水圈扩散并淡出，每个水圈相位错开。
                    let cyc = 0.40 + 0.40 * r3;
                    let mut ph = (time_s / cyc + r4 * 9.0) % 1.0;
                    if ph < 0.0 {
                        ph += 1.0;
                    }
                    let rad_m = (0.035 + 0.30 * ph.powf(0.62)) * (0.80 + 0.40 * r5);
                    let fade = (1.0 - ph).powf(1.55);
                    let base_a = (0.50 * fade * (0.65 + 0.35 * r2)).clamp(0.0, 0.58);
                    let y_ring = (gy + 0.012) * 1000.0;
                    // 水圈：世界 XZ 平面上的 16 边形，投影成透视椭圆（细线，1 px）。
                    const SEGS: usize = 16;
                    let mut prev: Option<(f32, f32, f32)> = None;
                    for s in 0..=SEGS {
                        let ang = s as f32 / SEGS as f32 * core::f32::consts::TAU;
                        let px = (gx + ang.cos() * rad_m) * 1000.0;
                        let pz = (gz + ang.sin() * rad_m) * 1000.0;
                        let cur = project_to_screen(
                            [px, y_ring, pz],
                            eye,
                            right,
                            up,
                            fwd,
                            wf,
                            hf,
                            tan_half,
                        );
                        if let (Some((ax, ay, acz)), Some((bx, by, bcz))) = (prev, cur) {
                            draw_line_band(
                                hb,
                                depth_all,
                                wu,
                                y_lo,
                                y_hi,
                                (ax, ay),
                                acz,
                                (bx, by),
                                bcz,
                                splash_col,
                                base_a,
                                false,
                                -1.0,
                                true,
                            );
                        }
                        prev = cur;
                    }
                    // 撞击瞬间的水花亮点（只在水圈刚出现时）；要求该像素确实是这块表面。
                    if ph < 0.34 {
                        let k_a = 1.0 - ph / 0.34;
                        let p_mm = [gx * 1000.0, (gy + 0.03) * 1000.0, gz * 1000.0];
                        if let Some((cx, cy, cz)) =
                            project_to_screen(p_mm, eye, right, up, fwd, wf, hf, tan_half)
                        {
                            let pi_x = cx.floor() as i32;
                            let pi_y = cy.floor() as i32;
                            if pi_x >= 0 && pi_y >= 0 && pi_x < wu as i32 && pi_y < hu as i32 {
                                let inv = depth_all[pi_y as usize * wu + pi_x as usize];
                                if inv > 0.0 {
                                    let z = 1.0 / inv;
                                    if z > cz - 450.0 && z < cz + 1400.0 {
                                        let radius = (0.8 + 1.5 * k_a).clamp(0.8, 2.2);
                                        let flick = 0.75 + 0.25 * r6;
                                        draw_flake_band(
                                            hb,
                                            depth_all,
                                            wu,
                                            y_lo,
                                            y_hi,
                                            cx,
                                            cy,
                                            cz,
                                            radius,
                                            [0.94, 0.98, 1.08],
                                            k_a * 0.62 * flick,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }

                // ══ 5) 暴风雪屏幕空间阵风条纹（近相机快速吹雪；低透明度叠加，不受几何遮挡） ══
                if blizzard_streaks && whiteout > 0.08 {
                    let n_streak = (320.0
                        * whiteout.clamp(0.0, 1.0)
                        * (wind_speed / 22.0).clamp(0.4, 1.4))
                        as u32;
                    // 世界风向投影到屏幕，得到条纹方向（相机转动时方向跟着变化）。
                    let c_mm = [center[0] * 1000.0, 2.0 * 1000.0, center[2] * 1000.0];
                    let d_mm = [
                        c_mm[0] + frame_ref.wind_dir[0] * 1000.0,
                        c_mm[1],
                        c_mm[2] + frame_ref.wind_dir[1] * 1000.0,
                    ];
                    let (dir_x, dir_y) = match (
                        project_to_screen(c_mm, eye, right, up, fwd, wf, hf, tan_half),
                        project_to_screen(d_mm, eye, right, up, fwd, wf, hf, tan_half),
                    ) {
                        (Some((ax, ay, _)), Some((bx, by, _))) => {
                            let dx = bx - ax;
                            let dy = by - ay;
                            let l = (dx * dx + dy * dy).sqrt().max(1e-4);
                            (dx / l, dy / l)
                        }
                        _ => (1.0, 0.0),
                    };
                    let streak_col = [1.06, 1.09, 1.16];
                    for k in 0..n_streak {
                        let r1 = hash01(k, 0xB112_0001);
                        let r2 = hash01(k, 0xB112_0002);
                        let r3 = hash01(k, 0xB112_0003);
                        let len = (46.0 + 150.0 * r3) * (wind_speed / 22.0).clamp(0.5, 1.3);
                        let span = wf + len * 2.0 + 40.0;
                        let x = ((r1 * span + time_s * wind_speed * (14.0 + 16.0 * r3)) % span)
                            - len
                            - 20.0;
                        let mut y = r2 * hf;
                        // 竖直上略微随机起伏 + 条纹沿风向倾斜（dir_y 很小）。
                        let wob = (time_s * 1.7 + r3 * 6.28).sin() * 3.0;
                        y += wob;
                        let x1 = x + dir_x * len;
                        let y1 = y + dir_y * len;
                        let steps = len.ceil().max(2.0) as usize;
                        let alpha_line = (0.035 + 0.065 * r3) * (0.50 + 0.50 * whiteout);
                        // 只处理与当前行带相交的部分。
                        let (ymin, ymax) = if y < y1 { (y, y1) } else { (y1, y) };
                        if ymax < y_lo as f32 || ymin >= y_hi as f32 {
                            continue;
                        }
                        for s in 0..=steps {
                            let t = s as f32 / steps as f32;
                            let px = (x + (x1 - x) * t).floor() as i32;
                            let py = (y + (y1 - y) * t).floor() as i32;
                            if px < 0 || py < 0 || px >= wu as i32 || py >= hu as i32 {
                                continue;
                            }
                            // 条带两端渐隐，避免明显硬边。
                            let fade = (t * (1.0 - t) * 4.0).clamp(0.0, 1.0);
                            blend_band(
                                hb,
                                wu,
                                y_lo,
                                y_hi,
                                px,
                                py,
                                streak_col,
                                alpha_line * fade,
                            );
                            blend_band(
                                hb,
                                wu,
                                y_lo,
                                y_hi,
                                px,
                                py + 1,
                                streak_col,
                                alpha_line * fade * 0.40,
                            );
                        }
                    }
                }
            });
        }
    });
}