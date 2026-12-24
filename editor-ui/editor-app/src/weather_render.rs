//! v0.94.0 天气渲染通道：在 HDR 光栅化之后、后处理之前执行（纯 CPU，读取已有深度 / 法线缓冲）。
//!
//! 管线：
//! 1) 逐像素天气合成（几何像素）：云量调色（去饱和 + 冷色 + 压暗）→ 迎雪面积雪（用物理积雪层
//!    `SnowField::sample_cm` 抽样厚薄 + 法线朝上程度 + 积雪量）→ 雨湿（压暗 + 冷色高光）→
//!    按 `能见度` 做指数距离雾化 → 白蒙程度叠加白雾。
//! 2) 天空像素：程序化阴云 / 暴风雪白蒙（值噪声 fbm 随阵风平移；纯屏幕无关方向，画在环境天顶上）。
//! 3) 3D 降水粒子：雨丝 / 雪片 / 暴风雪斜向吹雪，全部按相机投影 + 逐像素深度测试（被几何遮挡就跳过）。
//! 4) 暴风雪屏幕空间阵风条纹：低透明度高速白线叠加白蒙。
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

/// 预测粒子屏幕坐标与相机前向深度（mm）；返回 None 表示在视锥外 / 相机后面。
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

/// 逐像素深度测试（scene_depth 存 1/z，z 为相机前向 mm）；场景几何比粒子更近就遮挡。
#[inline]
fn occluded(depth: &[f32], idx: usize, cz: f32) -> bool {
    let inv = depth[idx];
    inv > 0.0 && (1.0 / inv) < cz - 220.0
}

#[allow(clippy::too_many_arguments)]
fn blend_px(hdr: &mut [f32], w: usize, h: usize, x: i32, y: i32, col: [f32; 3], a: f32) {
    if a <= 0.001 || x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
        return;
    }
    let o = (y as usize * w + x as usize) * 3;
    let a = a.clamp(0.0, 1.0);
    for k in 0..3 {
        hdr[o + k] = hdr[o + k] * (1.0 - a) + col[k] * a;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_flake(
    hdr: &mut [f32],
    depth: &[f32],
    w: usize,
    h: usize,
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
    let r2 = r * r;
    for y in y0..=y1 {
        if y < 0 || y >= h as i32 {
            continue;
        }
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
            blend_px(hdr, w, h, x, y, col, alpha * k);
        }
    }
}

/// 带深度测试的屏幕空间线段（雨丝 / 吹雪），按主轴步进，逐像素检查深度遮挡。
#[allow(clippy::too_many_arguments)]
fn draw_streak(
    hdr: &mut [f32],
    depth: &[f32],
    w: usize,
    h: usize,
    p0: (f32, f32),
    cz0: f32,
    p1: (f32, f32),
    cz1: f32,
    col: [f32; 3],
    alpha: f32,
) {
    let dx = p1.0 - p0.0;
    let dy = p1.1 - p0.1;
    let steps = dx.abs().max(dy.abs()).ceil().max(1.0);
    if steps > 2048.0 {
        return;
    }
    let steps = steps as usize;
    let a = alpha / (1.0 + steps as f32 * 0.02);
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let x = p0.0 + dx * t;
        let y = p0.1 + dy * t;
        let ix = x.floor() as i32;
        let iy = y.floor() as i32;
        if ix < 0 || iy < 0 || ix >= w as i32 || iy >= h as i32 {
            continue;
        }
        let idx = iy as usize * w + ix as usize;
        let cz = lerp(cz0, cz1, t);
        if occluded(depth, idx, cz) {
            continue;
        }
        blend_px(hdr, w, h, ix, iy, col, a * 1.6);
        blend_px(hdr, w, h, ix, iy + 1, col, a * 0.45);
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

/// v0.94.0 天气主通道。`hdr` = 线性 HDR 长度 w*h*3；`depth` = 1/z（z 为相机前向 mm）；
/// `normals` = 相机基下的视空间法线（与 SSAO / SSR 同一份）。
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

    // 天气天空基色：阴天 = 冷灰蓝，暴风雪 = 更亮的风暴灰蓝（比雾色亮一档，白雪花才能显出来）。
    let overcast_sky = [0.38, 0.42, 0.50];
    let storm_sky = [0.46, 0.51, 0.60];
    let sky_base = mix3(overcast_sky, storm_sky, whiteout.powf(0.8));
    let snow_col = [
        1.02 * (0.82 - 0.08 * cloud + 0.10 * whiteout),
        1.05 * (0.82 - 0.08 * cloud + 0.10 * whiteout),
        1.12 * (0.82 - 0.08 * cloud + 0.10 * whiteout),
    ];
    let cloud_seed = 0x00C1_0D94u32;

    // ── 1) 逐像素天气合成（天空 / 几何） ─────────────────────────────
    for y in 0..hu {
        let v = (y as f32 + 0.5) / hf;
        let ndcy = (1.0 - 2.0 * v) * tan_half;
        for x in 0..wu {
            let i = y * wu + x;
            let o = i * 3;
            let u = (x as f32 + 0.5) / wf;
            let ndcx = (u * 2.0 - 1.0) * tan_half * aspect;
            let ray = [right[0] * ndcx + up[0] * ndcy + fwd[0],
                right[1] * ndcx + up[1] * ndcy + fwd[1],
                right[2] * ndcx + up[2] * ndcy + fwd[2]];
            let d = depth[i];
            if d <= 0.0 {
                // 天空：阴云 fbm（随阵风平移）+ 暴风雪白蒙。
                if cloud > 0.02 {
                    let dir = norm3(ray);
                    let horizon_k = 1.0 / (dir[1].abs() + 0.16);
                    let uu = dir[0] * horizon_k * 1.35 + time_s * wind_x * 0.012;
                    let vv = dir[2] * horizon_k * 1.35 + time_s * wind_z * 0.012;
                    let cl = fbm2(uu, vv, cloud_seed);
                    let shade = 0.72 + 0.42 * cl;
                    let c = [
                        sky_base[0] * shade,
                        sky_base[1] * shade,
                        sky_base[2] * shade,
                    ];
                    // 地平线附近稍亮，天顶稍暗（阴天散射）。
                    let hz = (1.0 - dir[1].clamp(0.0, 1.0)).powf(2.0);
                    let c = mix3(c, fog, hz * 0.35);
                    let w_sky = (cloud * 0.94).clamp(0.0, 1.0);
                    for k in 0..3 {
                        hdr[o + k] = lerp(hdr[o + k], c[k], w_sky);
                    }
                }
                if whiteout > 0.01 {
                    let veil = (whiteout * 0.72).clamp(0.0, 0.95);
                    for k in 0..3 {
                        hdr[o + k] = lerp(hdr[o + k], fog[k], veil);
                    }
                }
                continue;
            }
            // 几何像素：重建世界位置 / 法线。
            let z_mm = 1.0 / d;
            let ray_len = (ray[0] * ray[0] + ray[1] * ray[1] + ray[2] * ray[2]).sqrt();
            let dist_m = z_mm * ray_len / 1000.0;
            let wx = (eye[0] + ray[0] * z_mm) / 1000.0;
            let wz = (eye[2] + ray[2] * z_mm) / 1000.0;
            let no = i * 3;
            let ns = [normals[no], normals[no + 1], normals[no + 2]];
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
            let mut c = [hdr[o], hdr[o + 1], hdr[o + 2]];

            // (a) 云量调色：去饱和、偏冷、压暗（迎雪 / 雨湿之前做，保证积雪是中性亮白）。
            if cloud > 0.02 {
                let lum = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
                let cool = [lum * 0.86, lum * 0.94, lum * 1.07];
                let grade = (cloud * 0.42).clamp(0.0, 0.55);
                c = mix3(c, cool, grade);
                let dim = 1.0 - 0.30 * cloud * (0.55 + 0.45 * (1.0 - whiteout));
                c = [c[0] * dim, c[1] * dim, c[2] * dim];
            }

            // (b) 迎雪面积雪：法线朝上 + 物理积雪层厚薄 + 总积雪量。
            if snow_cover > 0.002 && nw[1] > 0.10 {
                let up_facing = smoothstep(0.10, 0.72, nw[1]);
                if up_facing > 0.001 {
                    let depth_cm = frame.snow_field.sample_cm(wx, wz);
                    let max_cm = frame.snow_field.max_cm.max(0.01);
                    let map = (depth_cm / max_cm).clamp(0.0, 1.0);
                    // 有雪的地方厚薄不均，边缘薄雪透出底层材质；被风吹薄的列也能微微见底。
                    let patch = (0.50 + 0.50 * map) * smoothstep(0.15, 1.6, depth_cm).max(0.28);
                    let w_snow = (snow_cover * up_facing * patch * 0.94).clamp(0.0, 0.94);
                    c = mix3(c, snow_col, w_snow);
                }
            }

            // (c) 雨湿：迎水面压暗 + 冷色天空反光（平地积水略亮）。
            if wetness > 0.01 && nw[1] > 0.22 {
                let up_facing = smoothstep(0.22, 0.80, nw[1]);
                let pn = noise2(wx * 0.35, wz * 0.35, 0x00A1_7E5D);
                let wet = (wetness * up_facing * (0.65 + 0.35 * pn)).clamp(0.0, 0.9);
                let dark = [c[0] * 0.60, c[1] * 0.63, c[2] * 0.68];
                let sheen = [0.065, 0.080, 0.105];
                let wetc = [
                    dark[0] + sheen[0] * (0.5 + pn),
                    dark[1] + sheen[1] * (0.5 + pn),
                    dark[2] + sheen[2] * (0.5 + pn),
                ];
                c = mix3(c, wetc, wet * 0.80);
                if nw[1] > 0.86 && wetness > 0.35 {
                    let puddle = smoothstep(0.58, 0.82, noise2(wx * 0.16 + 3.1, wz * 0.16, 0x00B7_11E2));
                    let refl = [fog[0] * 0.72, fog[1] * 0.76, fog[2] * 0.84];
                    c = mix3(c, refl, puddle * (wetness - 0.35) * 0.85);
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
            hdr[o] = c[0];
            hdr[o + 1] = c[1];
            hdr[o + 2] = c[2];
        }
    }

    // ── 2) 3D 降水粒子（雨丝 / 雪片 / 暴风雪吹雪） ─────────────────
    // 相机前方 3..60 m 的体积：以相机前 28 m 为中心、水平 ±30 m、竖直 0..20 m。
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
        (1500.0 * (rain_len / 18.0).clamp(0.25, 1.2)).round() as u32
    } else {
        0
    };
    let blizzard_streaks = (wind_x * wind_x + wind_z * wind_z).sqrt() > 9.0 && snow_len > 0.05;
    // 雪片速度：下落 1.3–2.2 m/s + 风 + 轻微横向飘移；暴风雪时投影成长斜线。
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
            center[0] + bx + wind_x * drift_scale * time_s + (time_s * 1.6 + phase).sin() * flutter,
            center[0],
            half_x,
        );
        let z = wrap_centered(
            center[2] + bz + wind_z * drift_scale * time_s + (time_s * 1.3 + phase).cos() * flutter,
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
        let Some((sx, sy, cz)) = project_to_screen(
            pos_mm, eye, right, up, fwd, wf, hf, tan_half,
        ) else {
            continue;
        };
        let dist = (cz / 1000.0).max(0.5);
        let radius = (0.075 / dist * focal_px).clamp(0.7, 3.6);
        let col = [
            1.00 + 0.22 * r1,
            1.04 + 0.22 * r1,
            1.14 + 0.24 * r1,
        ];
        let alpha = (0.42 + 0.45 * r3) * (0.72 + 0.28 * (1.0 - whiteout));
        if exposure > 0.0 {
            let prev_mm = [
                (pos_m[0] - vel[0] * exposure) * 1000.0,
                (pos_m[1] - vel[1] * exposure) * 1000.0,
                (pos_m[2] - vel[2] * exposure) * 1000.0,
            ];
            if let Some((px, py, pcz)) = project_to_screen(
                prev_mm, eye, right, up, fwd, wf, hf, tan_half,
            ) {
                draw_streak(
                    hdr,
                    depth,
                    wu,
                    hu,
                    (px, py),
                    pcz,
                    (sx, sy),
                    cz,
                    col,
                    alpha * 0.82,
                );
                continue;
            }
        }
        draw_flake(hdr, depth, wu, hu, sx, sy, cz, radius, col, alpha);
    }
    for i in 0..rain_count {
        let r1 = hash01(i, 0x7A11_0001);
        let r2 = hash01(i, 0x7A11_0002);
        let r3 = hash01(i, 0x7A11_0003);
        let bx = (r1 * 2.0 - 1.0) * half_x;
        let bz = (r2 * 2.0 - 1.0) * half_z;
        let fall = 7.5 + r3 * 3.0;
        let x = wrap_centered(
            center[0] + bx + wind_x * 0.32 * time_s,
            center[0],
            half_x,
        );
        let z = wrap_centered(
            center[2] + bz + wind_z * 0.32 * time_s,
            center[2],
            half_z,
        );
        let mut y = top_y - (r2 * top_y + fall * time_s) % top_y;
        if y < 0.0 {
            y += top_y;
        }
        let exposure = 0.036f32;
        let vel = [wind_x * 0.42, -fall, wind_z * 0.42];
        let start_mm = [x * 1000.0, y * 1000.0, z * 1000.0];
        let end_mm = [
            (x - vel[0] * exposure) * 1000.0,
            (y - vel[1] * exposure) * 1000.0,
            (z - vel[2] * exposure) * 1000.0,
        ];
        let Some((sx, sy, cz)) = project_to_screen(
            start_mm, eye, right, up, fwd, wf, hf, tan_half,
        ) else {
            continue;
        };
        let Some((ex, ey, ecz)) = project_to_screen(
            end_mm, eye, right, up, fwd, wf, hf, tan_half,
        ) else {
            continue;
        };
        let col = [0.62, 0.70, 0.82];
        let alpha = (0.18 + 0.26 * r3) * (0.55 + 0.45 * (1.0 - whiteout));
        draw_streak(
            hdr,
            depth,
            wu,
            hu,
            (sx, sy),
            cz,
            (ex, ey),
            ecz,
            col,
            alpha,
        );
    }

    // ── 3) 暴风雪屏幕空间阵风条纹（近相机快速吹雪；低透明度叠加，不受几何遮挡） ──
    if blizzard_streaks && whiteout > 0.08 {
        let speed = (wind_x * wind_x + wind_z * wind_z).sqrt();
        let n_streak = (320.0 * whiteout.clamp(0.0, 1.0) * (speed / 22.0).clamp(0.4, 1.4)) as u32;
        // 世界风向投影到屏幕，得到条纹方向（相机转动时方向跟着变化）。
        let c_mm = [center[0] * 1000.0, 2.0 * 1000.0, center[2] * 1000.0];
        let d_mm = [
            c_mm[0] + frame.wind_dir[0] * 1000.0,
            c_mm[1],
            c_mm[2] + frame.wind_dir[1] * 1000.0,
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
            let len = (46.0 + 150.0 * r3) * (speed / 22.0).clamp(0.5, 1.3);
            let span = wf + len * 2.0 + 40.0;
            let x = ((r1 * span + time_s * speed * (14.0 + 16.0 * r3)) % span) - len - 20.0;
            let mut y = r2 * hf;
            // 竖直上略微随机起伏 + 条纹沿风向倾斜（dir_y 很小）。
            let wob = (time_s * 1.7 + r3 * 6.28).sin() * 3.0;
            y += wob;
            let x1 = x + dir_x * len;
            let y1 = y + dir_y * len;
            let steps = len.ceil().max(2.0) as usize;
            let alpha_line = (0.035 + 0.065 * r3) * (0.50 + 0.50 * whiteout);
            for s in 0..=steps {
                let t = s as f32 / steps as f32;
                let px = (x + (x1 - x) * t).floor() as i32;
                let py = (y + (y1 - y) * t).floor() as i32;
                if px < 0 || py < 0 || px >= wu as i32 || py >= hu as i32 {
                    continue;
                }
                // 条带两端渐隐，避免明显硬边。
                let fade = (t * (1.0 - t) * 4.0).clamp(0.0, 1.0);
                blend_px(hdr, wu, hu, px, py, streak_col, alpha_line * fade);
                blend_px(hdr, wu, hu, px, py + 1, streak_col, alpha_line * fade * 0.40);
            }
        }
    }
}