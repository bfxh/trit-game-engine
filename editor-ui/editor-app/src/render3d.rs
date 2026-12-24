//! 场景视口「真渲染」：CPU 软件光栅化器（透视相机 + z-buffer + 真实贴图 + 光照 + 自发光）。
//!
//! 不再用 `render.half_mm` 的假色块代理，而是读工程真实资产（`assets/assets.json`、
//! `assets/textures/*.png`、`assets/models/*.glb`），按和游戏进程 `trit-window` /
//! `lssmj-scene-wgpu` 同一套契约把 `trit-scene` 的场景画出来：
//!
//! - 材质按实体 `render.asset` 从 `assets.json` 取：`base_color` / `metallic` / `roughness` /
//!   `emissive` / `emissive_strength` / `texture` / `model` / `uv_scale`；
//! - 材质带 `model` 的（水晶 10..=17 → `models/crystal_sentinel.glb` 的晶体双锥网格）直接
//!   画真实 glb 网格（按 half_mm 等比装箱），不再画盒子；
//! - 其余（地板 / 塔 / 梁 / 柱）画带 UV 的盒体，UV 按 `uv_scale` 平铺，贴真实 PNG；
//! - 相机与视口 `OrbitCam` 完全一致（同 yaw/pitch/dist/target，垂直 fov 60°），
//!   世界变换取 `Scene::world_transform`；背景像素 alpha=0，egui 的透视网格从空处透出；
//! - 多线程按扫描带并行光栅化；只在相机 / 场景 / 视口尺寸变化时重渲，否则复用纹理。

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use egui::{Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions};
use serde::{Deserialize, Serialize};
use trit_scene::{ComponentValue, EntityId, Scene};

use crate::kernel_scene::OrbitCam;

const Q30: f64 = 1_073_741_824.0;
/// 近平面（毫米）：顶点在相机前方少于它整三角形丢弃（和视口原投影一致）。
const NEAR_MM: f32 = 40.0;
/// 垂直 fov 半角正切（tan 30°，和 OrbitCam::project 的 0.5773503 一致）。
const TAN_HALF_FOV: f32 = 0.577_350_3;

// 光照（世界空间；方向是「指向光源」的单位向量，模长≈1）。
const KEY_DIR: [f32; 3] = [-0.38, 0.86, 0.34];
const KEY_COL: [f32; 3] = [1.0, 0.95, 0.88];
const FILL_DIR: [f32; 3] = [0.55, 0.30, -0.78];
const FILL_COL: [f32; 3] = [0.55, 0.68, 0.95];
/// 背侧暖色环境补光（从镜头这一侧补亮朝向镜头的 -X / -Z 面）。
const BACK_DIR: [f32; 3] = [-0.62, 0.25, 0.74];
const BACK_COL: [f32; 3] = [1.0, 0.86, 0.72];

// ─────────────────────────── assets.json ───────────────────────────

#[derive(Deserialize)]
struct AssetsJson {
    #[serde(default)]
    textures: Vec<TexDef>,
    #[serde(default)]
    models: Vec<ModelDef>,
    #[serde(default)]
    materials: Vec<MatDef>,
}

#[derive(Deserialize)]
struct TexDef {
    id: u32,
    path: String,
}

#[derive(Deserialize)]
struct ModelDef {
    id: u32,
    path: String,
}

fn d_base() -> [f32; 4] {
    [0.8, 0.8, 0.8, 1.0]
}
fn d_zero3() -> [f32; 3] {
    [0.0; 3]
}
fn d_zero() -> f32 {
    0.0
}
fn d_uv() -> f32 {
    1.0
}

#[derive(Deserialize, Clone)]
struct MatDef {
    asset: u32,
    #[serde(default = "d_base")]
    base_color: [f32; 4],
    #[serde(default = "d_zero")]
    metallic: f32,
    #[serde(default = "d_zero")]
    roughness: f32,
    #[serde(default = "d_zero3")]
    emissive: [f32; 3],
    #[serde(default = "d_zero")]
    emissive_strength: f32,
    #[serde(default)]
    texture: Option<u32>,
    #[serde(default)]
    model: Option<u32>,
    #[serde(default = "d_uv")]
    uv_scale: f32,
}

#[derive(Clone)]
struct Material {
    base: [f32; 3],
    metallic: f32,
    roughness: f32,
    emissive: [f32; 3],
    emissive_strength: f32,
    texture: Option<u32>,
    model: Option<u32>,
    uv_scale: f32,
}

impl Material {
    fn from_def(d: &MatDef) -> Self {
        Self {
            base: [d.base_color[0], d.base_color[1], d.base_color[2]],
            metallic: d.metallic,
            roughness: d.roughness,
            emissive: d.emissive,
            emissive_strength: d.emissive_strength,
            texture: d.texture,
            model: d.model,
            uv_scale: if d.uv_scale > 0.0 { d.uv_scale } else { 1.0 },
        }
    }
}

/// 没有 assets.json 时的兜底材质（和旧版视口色板同色系，但仍有真实光照）。
fn fallback_material(asset: u32) -> Material {
    let base = match asset {
        1 => [0.50, 0.56, 0.64],
        2 => [0.72, 0.66, 0.56],
        10 => [0.15, 0.90, 1.0],
        11 => [0.95, 0.25, 0.75],
        12 => [1.0, 0.75, 0.20],
        13 => [0.35, 1.0, 0.50],
        14 => [1.0, 0.42, 0.18],
        15 => [0.62, 0.35, 1.0],
        16 => [0.20, 0.48, 1.0],
        17 => [1.0, 0.35, 0.55],
        _ => [0.62, 0.55, 0.45],
    };
    let glow = matches!(asset, 10..=17);
    Material {
        base,
        metallic: if glow { 0.25 } else { 0.08 },
        roughness: if glow { 0.2 } else { 0.82 },
        emissive: if glow { base } else { [0.0; 3] },
        emissive_strength: if glow { 0.9 } else { 0.0 },
        texture: None,
        model: None,
        uv_scale: 1.0,
    }
}

// ─────────────────────────── 贴图 ───────────────────────────

fn srgb_to_lin(u: u8) -> f32 {
    let x = u as f32 / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_lut() -> &'static [u8; 4096] {
    static LUT: OnceLock<[u8; 4096]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0u8; 4096];
        for (i, slot) in t.iter_mut().enumerate() {
            let x = i as f32 / 4095.0;
            let y = if x <= 0.003_130_8 {
                12.92 * x
            } else {
                1.055 * x.powf(1.0 / 2.4) - 0.055
            };
            *slot = (y * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
        t
    })
}

#[inline]
fn lin_to_srgb8(x: f32) -> u8 {
    let i = (x.clamp(0.0, 1.0) * 4095.0 + 0.5) as usize;
    srgb_lut()[i.min(4095)]
}

#[derive(Clone)]
struct TexImage {
    w: usize,
    h: usize,
    /// 线性空间 RGB。
    px: Vec<[f32; 3]>,
}

impl TexImage {
    fn from_png(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        let mut px = Vec::with_capacity((w * h) as usize);
        for p in img.pixels() {
            let [r, g, b, _] = p.0;
            px.push([srgb_to_lin(r), srgb_to_lin(g), srgb_to_lin(b)]);
        }
        Some(Self {
            w: w as usize,
            h: h as usize,
            px,
        })
    }

    /// 双线性采样 + 重复平铺（uv 单位：1.0 = 一张贴图）。
    #[inline]
    fn sample(&self, u: f32, v: f32) -> [f32; 3] {
        let w = self.w as f32;
        let h = self.h as f32;
        let x = u * w - 0.5;
        let y = v * h - 0.5;
        let x0 = x.floor();
        let y0 = y.floor();
        let fx = x - x0;
        let fy = y - y0;
        let ix0 = (x0 as i64).rem_euclid(self.w as i64) as usize;
        let iy0 = (y0 as i64).rem_euclid(self.h as i64) as usize;
        let ix1 = (ix0 + 1) % self.w;
        let iy1 = (iy0 + 1) % self.h;
        let c00 = self.px[iy0 * self.w + ix0];
        let c10 = self.px[iy0 * self.w + ix1];
        let c01 = self.px[iy1 * self.w + ix0];
        let c11 = self.px[iy1 * self.w + ix1];
        let mut out = [0.0f32; 3];
        for k in 0..3 {
            let a = c00[k] + (c10[k] - c00[k]) * fx;
            let b = c01[k] + (c11[k] - c01[k]) * fx;
            out[k] = a + (b - a) * fy;
        }
        out
    }
}

// ─────────────────────────── GLB 网格 ───────────────────────────

#[derive(Clone)]
pub(crate) struct MeshData {
    pub(crate) pos: Vec<[f32; 3]>,
    pub(crate) nrm: Vec<[f32; 3]>,
    pub(crate) uv: Vec<[f32; 2]>,
    pub(crate) idx: Vec<u32>,
    pub(crate) min: [f32; 3],
    pub(crate) max: [f32; 3],
}

/// 从一个 accessor 取原始数据：(componentType, comps, count, stride, slice)。
fn accessor_data<'a>(
    j: &'a serde_json::Value,
    bin: &'a [u8],
    idx: usize,
) -> Option<(u32, usize, usize, usize, &'a [u8])> {
    let acc = j.get("accessors")?.get(idx)?;
    let comp_type = acc.get("componentType")?.as_u64()? as u32;
    let count = acc.get("count")?.as_u64()? as usize;
    let comps = match acc.get("type")?.as_str()? {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        "MAT4" => 16,
        _ => return None,
    };
    let bv_idx = acc.get("bufferView")?.as_u64()? as usize;
    let bv = j.get("bufferViews")?.get(bv_idx)?;
    let bv_off = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let acc_off = acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let size = match comp_type {
        5120 | 5121 => 1usize,
        5122 | 5123 => 2,
        5125 | 5126 => 4,
        _ => return None,
    };
    let comp_size = comps * size;
    let bv_stride = bv.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let stride = if bv_stride == 0 { comp_size } else { bv_stride };
    if count == 0 {
        return None;
    }
    let start = bv_off + acc_off;
    let end = start + stride * (count - 1) + comp_size;
    let slice = bin.get(start..end)?;
    Some((comp_type, comps, count, stride, slice))
}

fn read_f32s<const N: usize>(
    j: &serde_json::Value,
    bin: &[u8],
    idx: usize,
) -> Option<Vec<[f32; N]>> {
    let (ct, comps, count, stride, data) = accessor_data(j, bin, idx)?;
    if comps != N || ct != 5126 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let base = i * stride;
        let mut row = [0.0f32; N];
        for (c, slot) in row.iter_mut().enumerate() {
            let o = base + c * 4;
            *slot = f32::from_le_bytes(data.get(o..o + 4)?.try_into().ok()?);
        }
        out.push(row);
    }
    Some(out)
}

fn read_indices(j: &serde_json::Value, bin: &[u8], idx: usize) -> Option<Vec<u32>> {
    let (ct, comps, count, stride, data) = accessor_data(j, bin, idx)?;
    if comps != 1 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * stride;
        let v = match ct {
            5121 => u32::from(*data.get(o)?),
            5123 => u16::from_le_bytes(data.get(o..o + 2)?.try_into().ok()?) as u32,
            5125 => u32::from_le_bytes(data.get(o..o + 4)?.try_into().ok()?),
            _ => return None,
        };
        out.push(v);
    }
    Some(out)
}

/// 读 `.glb` 的第一个网格（POSITION / NORMAL / TEXCOORD_0 / indices），静止姿势，不蒙皮。
pub(crate) fn load_glb_mesh(path: &Path) -> Option<MeshData> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
        return None;
    }
    let mut off = 12usize;
    let mut json: Option<serde_json::Value> = None;
    let mut bin: Option<&[u8]> = None;
    while off + 8 <= bytes.len() {
        let len = u32::from_le_bytes(bytes.get(off..off + 4)?.try_into().ok()?) as usize;
        let ty = bytes.get(off + 4..off + 8)?;
        let data = bytes.get(off + 8..off + 8 + len)?;
        if ty == b"JSON" {
            json = serde_json::from_slice(data).ok();
        } else if ty == b"BIN\0" {
            bin = Some(data);
        }
        off += 8 + len;
    }
    let j = json?;
    let bin = bin?;
    let prim = j
        .get("meshes")?
        .as_array()?
        .first()?
        .get("primitives")?
        .as_array()?
        .first()?;
    let attrs = prim.get("attributes")?;
    let pos_acc = attrs.get("POSITION")?.as_u64()? as usize;
    let pos = read_f32s::<3>(&j, bin, pos_acc)?;
    let nrm_acc = attrs.get("NORMAL").and_then(|v| v.as_u64()).map(|v| v as usize);
    let mut nrm = match nrm_acc {
        Some(a) => read_f32s::<3>(&j, bin, a).unwrap_or_default(),
        None => Vec::new(),
    };
    if nrm.len() != pos.len() {
        nrm = vec![[0.0, 1.0, 0.0]; pos.len()];
    }
    let uv_acc = attrs
        .get("TEXCOORD_0")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize);
    let mut uv = match uv_acc {
        Some(a) => read_f32s::<2>(&j, bin, a).unwrap_or_default(),
        None => Vec::new(),
    };
    if uv.len() != pos.len() {
        uv = vec![[0.0, 0.0]; pos.len()];
    }
    let idx = match prim.get("indices").and_then(|v| v.as_u64()) {
        Some(a) => read_indices(&j, bin, a as usize)?,
        None => (0..pos.len() as u32).collect(),
    };
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in &pos {
        for a in 0..3 {
            min[a] = min[a].min(p[a]);
            max[a] = max[a].max(p[a]);
        }
    }
    Some(MeshData {
        pos,
        nrm,
        uv,
        idx,
        min,
        max,
    })
}

/// 4×4 列主序矩阵（glTF 约定）。
type M4 = [f32; 16];

fn m4_identity() -> M4 {
    [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]
}

fn m4_mul(a: M4, b: M4) -> M4 {
    let mut o = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            let mut s = 0.0f32;
            for k in 0..4 {
                s += a[k * 4 + row] * b[col * 4 + k];
            }
            o[col * 4 + row] = s;
        }
    }
    o
}

fn m4_point(m: M4, p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

fn node_matrix(n: &serde_json::Value) -> M4 {
    if let Some(arr) = n.get("matrix").and_then(|v| v.as_array()) {
        if arr.len() == 16 {
            let mut m = [0.0f32; 16];
            for (i, slot) in m.iter_mut().enumerate() {
                *slot = arr[i].as_f64().unwrap_or(0.0) as f32;
            }
            return m;
        }
    }
    let q: Vec<f32> = n
        .get("rotation")
        .and_then(|v| v.as_array())
        .map(|a| {
            (0..4)
                .map(|i| a.get(i).and_then(|x| x.as_f64()).unwrap_or(if i == 3 { 1.0 } else { 0.0 }) as f32)
                .collect()
        })
        .unwrap_or_else(|| vec![0.0, 0.0, 0.0, 1.0]);
    let s: Vec<f32> = n
        .get("scale")
        .and_then(|v| v.as_array())
        .map(|a| (0..3).map(|i| a.get(i).and_then(|x| x.as_f64()).unwrap_or(1.0) as f32).collect())
        .unwrap_or_else(|| vec![1.0, 1.0, 1.0]);
    let t: Vec<f32> = n
        .get("translation")
        .and_then(|v| v.as_array())
        .map(|a| (0..3).map(|i| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32).collect())
        .unwrap_or_else(|| vec![0.0, 0.0, 0.0]);
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let r = [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * w),
        2.0 * (x * z - y * w),
        2.0 * (x * y - z * w),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + x * w),
        2.0 * (x * z + y * w),
        2.0 * (y * z - x * w),
        1.0 - 2.0 * (x * x + y * y),
    ];
    [
        r[0] * s[0], r[1] * s[0], r[2] * s[0], 0.0,
        r[3] * s[1], r[4] * s[1], r[5] * s[1], 0.0,
        r[6] * s[2], r[7] * s[2], r[8] * s[2], 0.0,
        t[0], t[1], t[2], 1.0,
    ]
}

/// 读 `.glb` 的**整棵节点树**：合并所有网格/图元，应用节点平移/旋转/缩放，返回世界坐标顶点与三角形。
/// 用于自定义舞台模型（人物/道具往往拆成多个网格并带节点变换，只取第一个网格会只剩一只鞋/一截头发）。
pub(crate) fn load_glb_world_mesh(path: &Path) -> Option<(Vec<[f32; 3]>, Vec<[u32; 3]>)> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
        return None;
    }
    let mut off = 12usize;
    let mut json: Option<serde_json::Value> = None;
    let mut bin: Option<&[u8]> = None;
    while off + 8 <= bytes.len() {
        let len = u32::from_le_bytes(bytes.get(off..off + 4)?.try_into().ok()?) as usize;
        let ty = bytes.get(off + 4..off + 8)?;
        let data = bytes.get(off + 8..off + 8 + len)?;
        if ty == b"JSON" {
            json = serde_json::from_slice(data).ok();
        } else if ty == b"BIN\0" {
            bin = Some(data);
        }
        off += 8 + len;
    }
    let j = json?;
    let bin = bin?;
    let nodes = j.get("nodes")?.as_array()?;
    let mut stack: Vec<(usize, M4)> = Vec::new();
    if let Some(scenes) = j.get("scenes").and_then(|v| v.as_array()) {
        let si = j.get("scene").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        if let Some(sc) = scenes.get(si).or_else(|| scenes.first()) {
            for r in sc.get("nodes").and_then(|v| v.as_array()).into_iter().flatten() {
                if let Some(i) = r.as_u64() {
                    stack.push((i as usize, m4_identity()));
                }
            }
        }
    }
    if stack.is_empty() {
        let mut child = vec![false; nodes.len()];
        for n in nodes {
            for c in n.get("children").and_then(|v| v.as_array()).into_iter().flatten() {
                if let Some(i) = c.as_u64() {
                    if let Some(b) = child.get_mut(i as usize) {
                        *b = true;
                    }
                }
            }
        }
        for (i, _) in nodes.iter().enumerate().filter(|(i, _)| !child[*i]) {
            stack.push((i, m4_identity()));
        }
    }
    let mut visited = vec![false; nodes.len()];
    let mut out_v: Vec<[f32; 3]> = Vec::new();
    let mut out_t: Vec<[u32; 3]> = Vec::new();
    let mut guard = 0usize;
    while let Some((ni, parent)) = stack.pop() {
        guard += 1;
        if guard > 100_000 || ni >= nodes.len() || visited[ni] {
            continue;
        }
        visited[ni] = true;
        let n = &nodes[ni];
        let world = m4_mul(parent, node_matrix(n));
        if let Some(mi) = n.get("mesh").and_then(|v| v.as_u64()).map(|v| v as usize) {
            if let Some(mesh) = j.get("meshes").and_then(|v| v.as_array()).and_then(|a| a.get(mi)) {
                for prim in mesh.get("primitives").and_then(|v| v.as_array()).into_iter().flatten() {
                    let Some(attrs) = prim.get("attributes") else { continue };
                    let Some(pa) = attrs.get("POSITION").and_then(|v| v.as_u64()) else { continue };
                    let Some(pos) = read_f32s::<3>(&j, bin, pa as usize) else { continue };
                    let idx = match prim.get("indices").and_then(|v| v.as_u64()) {
                        Some(a) => match read_indices(&j, bin, a as usize) {
                            Some(v) => v,
                            None => continue,
                        },
                        None => (0..pos.len() as u32).collect(),
                    };
                    let npos = pos.len();
                    let base = out_v.len() as u32;
                    for p in pos {
                        out_v.push(m4_point(world, p));
                    }
                    for ch in idx.chunks_exact(3) {
                        let (a, b, c) = (ch[0] as usize, ch[1] as usize, ch[2] as usize);
                        if a < npos && b < npos && c < npos {
                            out_t.push([base + ch[0], base + ch[1], base + ch[2]]);
                        }
                    }
                }
            }
        }
        for c in n.get("children").and_then(|v| v.as_array()).into_iter().flatten() {
            if let Some(i) = c.as_u64() {
                stack.push((i as usize, world));
            }
        }
    }
    if out_v.is_empty() || out_t.is_empty() {
        None
    } else {
        Some((out_v, out_t))
    }
}

// ─────────────────────────── 渲染设置（后处理） ───────────────────────────

/// 场景视口后处理参数（v0.80.0）。线性 HDR 光栅化后统一做：曝光 → 泛光 → 色调映射 → 暗角 → sRGB。
/// 存在 `SceneRenderer.settings` 里，随 `ui.toml` 落盘；改动会进缓存键触发重渲。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderSettings {
    /// 曝光倍率（0.25..=4.0，默认 1.0）。
    pub exposure: f32,
    /// ACES 风格色调映射（默认开：高光压回、不直接爆白）。
    pub tonemap: bool,
    /// 泛光强度（0..=2.0，默认 0.30；0 = 关）。
    pub bloom: f32,
    /// 泛光亮度阈值（0.2..=4.0，默认 1.0；只让自发光 / 高光部分泛光）。
    pub bloom_threshold: f32,
    /// 暗角强度（0..=1.0，默认 0.20；0 = 关）。
    pub vignette: f32,
    /// 背景：0 透明（默认，透出网格）/ 1 暮色渐变 / 2 夜空渐变。
    pub bg: u8,
    /// 主光方向阴影（v0.81.0，默认开：1024² 正交深度图 + 3×3 PCF 软阴影）。
    pub shadows: bool,
    /// 阴影强度（0..=1.0，默认 0.78；只压主光直射，环境光 / 补光不受影响）。
    pub shadow_strength: f32,
    /// 阴影柔和度（v0.83.0，0..=1.0，默认 0.55）：0 = 锐利 3×3 PCF；>0 = PCSS 接触硬化软阴影。
    pub shadow_softness: f32,
    /// 屏幕空间环境光遮蔽 SSAO（v0.82.0，默认开：12 样本半球 + 3×3 模糊）。
    pub ssao: bool,
    /// SSAO 强度（0..=1.0，默认 0.65；按像素环境光权重暗化，自发光不受影响）。
    pub ssao_strength: f32,
    /// 程序化 IBL 环境光（v0.84.0，默认开：天空渐变 + 太阳光斑 + 地面反弹）。
    pub ibl: bool,
    /// IBL 强度（0..=2.0，默认 0.65；0 = 关，只留原固定三光源环境光）。
    pub ibl_strength: f32,
    /// HDRI 环境贴图路径（v0.85.0，默认空 = 程序化天空；相对路径落在 assets 目录，
    /// 如 `"hdri/golden_hour.hdr"`；把 .hdr 拖进窗口也会直接填这里）。
    pub hdri: String,
    /// 屏幕空间反射 SSR（v0.86.0，默认开：光滑 / 金属表面沿反射向量在深度缓冲里步进，
    /// 命中场景几何就按 Fresnel × 粗糙度权重把反射色混入像素）。
    pub ssr: bool,
    /// SSR 强度（0..=1.0，默认 0.65；0 = 关）。
    pub ssr_strength: f32,
    /// HDRI 旋转角（v0.86.0，度，0..360，默认 0）：环境绕 +Y 旋转，用来对齐 HDRI 太阳与场景主光。
    pub hdri_rot: f32,
    /// HDRI 亮度（v0.86.0，0.1..8.0，默认 1.0）：只缩放 HDRI 天空背景与 HDRI 驱动的 IBL 辐照 / 高光。
    pub hdri_exposure: f32,
    /// 大气雾（v0.87.0，默认关）：距离雾 + 指数高度衰减 + 太阳前向散射；雾色取 HDRI 地平线（无 HDRI 用暮色地平）。
    pub fog: bool,
    /// 雾密度（0..=2.0，默认 0.45；消光系数 = density × 0.018 /m）。
    pub fog_density: f32,
    /// 高度衰减（0..=1.0，默认 0.50；0 = 均匀距离雾，1 = 只保留贴地指数高度雾 H = 5 m）。
    pub fog_falloff: f32,
    /// 太阳前向散射强度（0..=1.0，默认 0.55；沿视线靠近主光方向的地平线亮雾）。
    pub fog_sun: f32,
    /// 反射探针（v0.88.0，默认关）：从探针位置捕获 6 面场景视图 → 64×32 等距柱状环境贴图，
    /// 开启后物体的 IBL 漫反射 / 高光反射改用它（天空背景仍按 HDRI / 程序化背景）。
    pub probe: bool,
    /// 探针位置 X（mm，世界坐标，默认 0；夹 ±200000）。
    pub probe_x: f32,
    /// 探针位置 Y（mm，默认 1600 ≈ 水晶簇中心高度；夹 ±200000）。
    pub probe_y: f32,
    /// 探针位置 Z（mm，默认 0；夹 ±200000）。
    pub probe_z: f32,
    /// 渲染缩放（v0.89.0，0.5..=1.0，默认 1.0）：视口内部渲染分辨率倍数（按线性纹理放大到显示尺寸）。
    /// 0.5 = 宽高各一半（1/4 像素）最快；0.75 ≈ 0.56× 像素；1.0 = 原生分辨率。只影响视口实时预览，
    /// 缩略图 / 探针捕获 / 导出走各自固定尺寸。
    pub render_scale: f32,
    /// 体积光 / 屏幕空间光轴（v0.92.0，默认关）：HDR 里超过 1.0 的亮像素（HDRI 太阳 / 强高光）在 1/4 分辨率
    /// 朝最亮区域（掩码亮度加权中心）径向拖 24 步（每步 ×0.94 衰减）后双线性叠回 HDR；纯屏幕空间近似，不读深度遮挡。
    pub godrays: bool,
    /// 体积光强度（0..=1.0，默认 0.55）。
    pub godray_strength: f32,
    /// 光线追踪反射（v0.93.0，默认关）：CPU BVH 对金属 / 光滑像素发 1 次反射光线，命中点按同一套
    /// 主光阴影 + 材质 + IBL 着色混入；开启时替代屏幕空间 SSR，未命中保留环境反射。
    pub raytrace: bool,
    /// 光追反射强度（0..=1.0，默认 0.85）。
    pub rt_strength: f32,
    /// 天气预设（v0.94.0，0 晴 / 1 阴 / 2 雾 / 3 雨 / 4 雪 / 5 暴风雪；0 = 关，画面逐字节不变）。
    pub weather: u8,
    /// 天气强度（0.05..=1.5，默认 1.0）：降水 / 云量 / 雾的倍率。
    pub weather_intensity: f32,
    /// 基础风速（0..=30 m/s，默认 2.0）：叠正弦 + 1/f 阵风后驱动粒子 / 吹雪 / 雪堆。
    pub weather_wind: f32,
    /// 近地面气温（°C，−40..=40，默认 18.0）：≤ −0.5°C 雪 / −0.5..1.5°C 雨夹雪 / ≥ 1.5°C 雨。
    pub weather_temp_c: f32,
    /// 地表积雪（0..=1，默认 0.0）：24×24 积雪层质量来源；气温 > 0°C 自动融雪。
    pub weather_snow_cover: f32,
    /// 天气动画（默认开）：非晴预设下按 30 fps 重渲粒子 / 阵风 / 云层。
    pub weather_anim: bool,
    /// 天气时间相位（秒；不落盘，仅运行时 / 确定性测试用）。
    #[serde(skip)]
    pub weather_time: f32,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            exposure: 1.0,
            tonemap: true,
            bloom: 0.30,
            bloom_threshold: 1.0,
            vignette: 0.20,
            bg: 0,
            shadows: true,
            shadow_strength: 0.78,
            shadow_softness: 0.55,
            ssao: true,
            ssao_strength: 0.65,
            ibl: true,
            ibl_strength: 0.65,
            hdri: String::new(),
            ssr: true,
            ssr_strength: 0.65,
            hdri_rot: 0.0,
            hdri_exposure: 1.0,
            fog: false,
            fog_density: 0.45,
            fog_falloff: 0.50,
            fog_sun: 0.55,
            probe: false,
            probe_x: 0.0,
            probe_y: 1600.0,
            probe_z: 0.0,
            render_scale: 1.0,
            godrays: false,
            godray_strength: 0.55,
            raytrace: false,
            rt_strength: 0.85,
            weather: 0,
            weather_intensity: 1.0,
            weather_wind: 2.0,
            weather_temp_c: 18.0,
            weather_snow_cover: 0.0,
            weather_anim: true,
            weather_time: 0.0,
        }
    }
}

impl RenderSettings {
    pub fn sanitized(mut self) -> Self {
        let f = |v: f32, lo: f32, hi: f32, d: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                d
            }
        };
        self.exposure = f(self.exposure, 0.25, 4.0, 1.0);
        self.bloom = f(self.bloom, 0.0, 2.0, 0.30);
        self.bloom_threshold = f(self.bloom_threshold, 0.2, 4.0, 1.0);
        self.vignette = f(self.vignette, 0.0, 1.0, 0.20);
        self.bg = self.bg.min(2);
        self.shadow_strength = f(self.shadow_strength, 0.0, 1.0, 0.78);
        self.shadow_softness = f(self.shadow_softness, 0.0, 1.0, 0.55);
        self.ssao_strength = f(self.ssao_strength, 0.0, 1.0, 0.65);
        self.ibl_strength = f(self.ibl_strength, 0.0, 2.0, 0.65);
        self.ssr_strength = f(self.ssr_strength, 0.0, 1.0, 0.65);
        self.hdri_rot = if self.hdri_rot.is_finite() {
            let r = self.hdri_rot % 360.0;
            if r < 0.0 {
                r + 360.0
            } else {
                r
            }
        } else {
            0.0
        };
        self.hdri_exposure = f(self.hdri_exposure, 0.1, 8.0, 1.0);
        self.fog_density = f(self.fog_density, 0.0, 2.0, 0.45);
        self.fog_falloff = f(self.fog_falloff, 0.0, 1.0, 0.50);
        self.fog_sun = f(self.fog_sun, 0.0, 1.0, 0.55);
        self.probe_x = f(self.probe_x, -200_000.0, 200_000.0, 0.0);
        self.probe_y = f(self.probe_y, -200_000.0, 200_000.0, 1600.0);
        self.probe_z = f(self.probe_z, -200_000.0, 200_000.0, 0.0);
        self.render_scale = f(self.render_scale, 0.5, 1.0, 1.0);
        self.godray_strength = f(self.godray_strength, 0.0, 1.0, 0.55);
        self.rt_strength = f(self.rt_strength, 0.0, 1.0, 0.85);
        self.weather = self.weather.min(crate::weather::PRESET_LABELS.len() as u8 - 1);
        self.weather_intensity = f(self.weather_intensity, 0.05, 1.5, 1.0);
        self.weather_wind = f(self.weather_wind, 0.0, 30.0, 2.0);
        self.weather_temp_c = f(self.weather_temp_c, -40.0, 40.0, 18.0);
        self.weather_snow_cover = f(self.weather_snow_cover, 0.0, 1.0, 0.0);
        self.weather_time = if self.weather_time.is_finite() {
            self.weather_time.clamp(0.0, 86_400.0)
        } else {
            0.0
        };
        self.hdri = self.hdri.trim().chars().take(512).collect();
        self
    }

    /// 进缓存键用的整数指纹（f32 用位模式，+0.0 归一）。
    /// v0.94.0：31 → 38 槽，追加天气 7 项（预设 / 强度 / 风 / 气温 / 积雪 / 动画 / 30 fps 时间相位）。
    pub fn key(&self) -> [u32; 38] {
        let s = self.clone().sanitized();
        let bits = |v: f32| if v == 0.0 { 0 } else { v.to_bits() };
        let hdri_key = if s.hdri.is_empty() {
            0
        } else {
            let mut h = DefaultHasher::new();
            s.hdri.hash(&mut h);
            h.finish() as u32
        };
        let weather_time_q = if s.weather_anim && s.weather != 0 {
            (s.weather_time * 30.0).floor() as u32
        } else {
            0
        };
        [
            bits(s.exposure),
            s.tonemap as u32,
            bits(s.bloom),
            bits(s.bloom_threshold),
            bits(s.vignette),
            s.bg as u32,
            s.shadows as u32,
            bits(s.shadow_strength),
            bits(s.shadow_softness),
            s.ssao as u32,
            bits(s.ssao_strength),
            s.ibl as u32,
            bits(s.ibl_strength),
            hdri_key,
            s.ssr as u32,
            bits(s.ssr_strength),
            bits(s.hdri_rot),
            bits(s.hdri_exposure),
            s.fog as u32,
            bits(s.fog_density),
            bits(s.fog_falloff),
            bits(s.fog_sun),
            s.probe as u32,
            bits(s.probe_x),
            bits(s.probe_y),
            bits(s.probe_z),
            bits(s.render_scale),
            s.godrays as u32,
            bits(s.godray_strength),
            s.raytrace as u32,
            bits(s.rt_strength),
            s.weather as u32,
            bits(s.weather_intensity),
            bits(s.weather_wind),
            bits(s.weather_temp_c),
            bits(s.weather_snow_cover),
            s.weather_anim as u32,
            weather_time_q,
        ]
    }

    /// 预设：0 默认 / 1 电影 / 2 明亮 / 3 干净（无后处理）。
    pub const PRESETS: [&'static str; 4] = ["默认", "电影", "明亮", "干净"];

    pub fn preset(i: usize) -> Self {
        match i {
            1 => Self {
                exposure: 1.12,
                tonemap: true,
                bloom: 0.85,
                bloom_threshold: 0.85,
                vignette: 0.42,
                bg: 1,
                shadows: true,
                shadow_strength: 0.90,
                shadow_softness: 0.78,
                ssao: true,
                ssao_strength: 0.80,
                ibl: true,
                ibl_strength: 0.85,
                hdri: String::new(),
                ssr: true,
                ssr_strength: 0.85,
                hdri_rot: 0.0,
                hdri_exposure: 1.0,
                fog: true,
                fog_density: 0.55,
                fog_falloff: 0.50,
                fog_sun: 0.65,
                probe: false,
                probe_x: 0.0,
                probe_y: 1600.0,
                probe_z: 0.0,
                render_scale: 1.0,
                godrays: true,
                godray_strength: 0.55,
                raytrace: true,
                rt_strength: 0.85,
                ..Self::default()
            },
            2 => Self {
                exposure: 1.45,
                tonemap: true,
                bloom: 0.25,
                bloom_threshold: 1.4,
                vignette: 0.06,
                bg: 2,
                shadows: true,
                shadow_strength: 0.55,
                shadow_softness: 0.45,
                ssao: true,
                ssao_strength: 0.45,
                ibl: true,
                ibl_strength: 0.55,
                hdri: String::new(),
                ssr: true,
                ssr_strength: 0.50,
                hdri_rot: 0.0,
                hdri_exposure: 1.0,
                fog: false,
                fog_density: 0.45,
                fog_falloff: 0.50,
                fog_sun: 0.55,
                probe: false,
                probe_x: 0.0,
                probe_y: 1600.0,
                probe_z: 0.0,
                render_scale: 1.0,
                godrays: false,
                godray_strength: 0.45,
                raytrace: false,
                rt_strength: 0.75,
                ..Self::default()
            },
            3 => Self {
                exposure: 1.0,
                tonemap: false,
                bloom: 0.0,
                bloom_threshold: 1.0,
                vignette: 0.0,
                bg: 0,
                shadows: true,
                shadow_strength: 0.78,
                shadow_softness: 0.55,
                ssao: true,
                ssao_strength: 0.65,
                ibl: true,
                ibl_strength: 0.65,
                hdri: String::new(),
                ssr: true,
                ssr_strength: 0.65,
                hdri_rot: 0.0,
                hdri_exposure: 1.0,
                fog: false,
                fog_density: 0.45,
                fog_falloff: 0.50,
                fog_sun: 0.55,
                probe: false,
                probe_x: 0.0,
                probe_y: 1600.0,
                probe_z: 0.0,
                render_scale: 1.0,
                godrays: false,
                godray_strength: 0.55,
                raytrace: false,
                rt_strength: 0.85,
                ..Self::default()
            },
            _ => Self::default(),
        }
    }

    pub const BG_LABELS: [&'static str; 3] = ["透明", "暮色", "夜空"];
}

/// 背景渐变（线性空间）：按归一化纵向位置 t（0 顶 → 1 底）插值。
fn bg_color(bg: u8, t: f32) -> [f32; 3] {
    let (top, bot) = match bg {
        1 => ([0.035, 0.045, 0.115], [0.30, 0.155, 0.13]),
        2 => ([0.004, 0.010, 0.032], [0.035, 0.065, 0.135]),
        _ => ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    };
    [
        top[0] + (bot[0] - top[0]) * t,
        top[1] + (bot[1] - top[1]) * t,
        top[2] + (bot[2] - top[2]) * t,
    ]
}

// ─────────────────────────── HDRI 环境贴图（v0.85.0） ───────────────────────────

/// 等距柱状 Radiance RGBE（.hdr）环境贴图（线性 RGB f32）。
/// 行 0 = 天顶（+Y），`u = 0.5` 朝向 +Z；加载时建好预滤波 mip 链（高光按粗糙度取层）
/// 与 32×16 余弦加权辐照度图（漫反射环境光）。纯 CPU，只读，可跨线程共享。
pub struct EnvMap {
    /// mips[0] 是基图，往下依次 2×2 盒式下采样（最多 7 层，用于粗糙度模糊）。
    mips: Vec<(usize, usize, Vec<[f32; 3]>)>,
    irr_w: usize,
    irr_h: usize,
    irr: Vec<[f32; 3]>,
    /// 基图最大通道值（显示 / 调试用）。
    pub peak: f32,
}

/// 快速 atan2（多项式近似，误差约 0.002 rad）：环境贴图每像素取样比 libm 省很多。
fn fast_atan2(y: f32, x: f32) -> f32 {
    if x == 0.0 && y == 0.0 {
        return 0.0;
    }
    let ax = x.abs();
    let ay = y.abs();
    let a = ay.min(ax) / ay.max(ax).max(1e-12);
    let s = a * a;
    let mut r = ((-0.046_496_475 * s + 0.159_314_22) * s - 0.327_622_76) * s * a + a;
    if ay > ax {
        r = std::f32::consts::FRAC_PI_2 - r;
    }
    if x < 0.0 {
        r = std::f32::consts::PI - r;
    }
    if y < 0.0 {
        -r
    } else {
        r
    }
}

/// 快速 asin（误差约 0.0005 rad），够环境贴图取样用。
fn fast_asin(y: f32) -> f32 {
    let y = y.clamp(-1.0, 1.0);
    let a = y.abs();
    let r = std::f32::consts::FRAC_PI_2
        - (1.0 - a).max(0.0).sqrt()
            * (1.570_728_8 - a * (0.212_114_4 - a * (0.074_261_0 - 0.018_729_3 * a)));
    if y < 0.0 {
        -r
    } else {
        r
    }
}

/// 方向（世界空间）→ 等距柱状 UV：u = atan2(x,z)/2π + 0.5，v = 0.5 − asin(y)/π（v=0 天顶）。
/// v0.86.0：把世界方向按 HDRI 旋转角（度）转到环境贴图局部空间（环境绕 +Y 旋转 rot_deg 度）。
fn env_rotate_dir(dir: [f32; 3], rot_deg: f32) -> [f32; 3] {
    if rot_deg == 0.0 {
        return dir;
    }
    let (s, c) = rot_deg.to_radians().sin_cos();
    [dir[0] * c - dir[2] * s, dir[1], dir[0] * s + dir[2] * c]
}

fn env_dir_to_uv(dir: [f32; 3]) -> (f32, f32) {
    let l = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2])
        .sqrt()
        .max(1e-9);
    let x = dir[0] / l;
    let y = dir[1] / l;
    let z = dir[2] / l;
    let u = 0.5 + fast_atan2(x, z) / std::f32::consts::TAU;
    let v = 0.5 - fast_asin(y) / std::f32::consts::PI;
    (u.rem_euclid(1.0), v.clamp(0.0, 1.0))
}

/// 等距柱状 UV → 方向（env_dir_to_uv 的逆）。
fn env_uv_to_dir(u: f32, v: f32) -> [f32; 3] {
    let theta = (u - 0.5) * std::f32::consts::TAU;
    let elev = (0.5 - v) * std::f32::consts::PI;
    let ce = elev.cos();
    [ce * theta.sin(), elev.sin(), ce * theta.cos()]
}

/// 等距柱状双线性采样（u 环绕、v 钳制）。
fn env_bilinear(px: &[[f32; 3]], w: usize, h: usize, u: f32, v: f32) -> [f32; 3] {
    if w == 0 || h == 0 {
        return [0.0; 3];
    }
    let fx = u.rem_euclid(1.0) * w as f32 - 0.5;
    let fy = v.clamp(0.0, 1.0) * h as f32 - 0.5;
    let x0 = fx.floor() as i32;
    let y0 = fy.floor() as i32;
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let xa = x0.rem_euclid(w as i32) as usize;
    let xb = (x0 + 1).rem_euclid(w as i32) as usize;
    let ya = y0.clamp(0, h as i32 - 1) as usize;
    let yb = (y0 + 1).clamp(0, h as i32 - 1) as usize;
    let p00 = px[ya * w + xa];
    let p10 = px[ya * w + xb];
    let p01 = px[yb * w + xa];
    let p11 = px[yb * w + xb];
    let mut o = [0.0f32; 3];
    for k in 0..3 {
        let top = p00[k] + (p10[k] - p00[k]) * tx;
        let bot = p01[k] + (p11[k] - p01[k]) * tx;
        o[k] = top + (bot - top) * ty;
    }
    o
}

fn radical_inverse(mut b: u32) -> f32 {
    b = (b << 16) | (b >> 16);
    b = ((b & 0x5555_5555) << 1) | ((b >> 1) & 0x5555_5555);
    b = ((b & 0x3333_3333) << 2) | ((b >> 2) & 0x3333_3333);
    b = ((b & 0x0F0F_0F0F) << 4) | ((b >> 4) & 0x0F0F_0F0F);
    b = ((b & 0x00FF_00FF) << 8) | ((b >> 8) & 0x00FF_00FF);
    (b as f32) * 2.328_306_4e-10
}

/// 余弦加权半球积分（漫反射辐照度 / π）：64 个 Hammersley 方向取平均。
fn env_integrate_diffuse(px: &[[f32; 3]], w: usize, h: usize, n: [f32; 3]) -> [f32; 3] {
    let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
    let n = [n[0] / nl, n[1] / nl, n[2] / nl];
    let helper = if n[1].abs() < 0.999 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    // t = normalize(helper × n)，b = n × t
    let mut t = [
        helper[1] * n[2] - helper[2] * n[1],
        helper[2] * n[0] - helper[0] * n[2],
        helper[0] * n[1] - helper[1] * n[0],
    ];
    let tl = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt().max(1e-6);
    t = [t[0] / tl, t[1] / tl, t[2] / tl];
    let b = [
        n[1] * t[2] - n[2] * t[1],
        n[2] * t[0] - n[0] * t[2],
        n[0] * t[1] - n[1] * t[0],
    ];
    const N: u32 = 64;
    let mut acc = [0.0f32; 3];
    for i in 0..N {
        let r = ((i as f32 + 0.5) / N as f32).sqrt();
        let phi = radical_inverse(i) * std::f32::consts::TAU;
        let lx = r * phi.cos();
        let ly = r * phi.sin();
        let lz = (1.0 - r * r).max(0.0).sqrt();
        let dir = [
            t[0] * lx + b[0] * ly + n[0] * lz,
            t[1] * lx + b[1] * ly + n[1] * lz,
            t[2] * lx + b[2] * ly + n[2] * lz,
        ];
        let (u, v) = env_dir_to_uv(dir);
        let c = env_bilinear(px, w, h, u, v);
        for k in 0..3 {
            acc[k] += c[k];
        }
    }
    let inv = 1.0 / N as f32;
    [acc[0] * inv, acc[1] * inv, acc[2] * inv]
}

/// 解析 Radiance RGBE（.hdr）字节流：支持标准 `-Y H +X W` 等距柱状、新式 RLE 与未压缩行。
/// 返回 `(宽, 高, 线性 RGB)`；单通道夹到 0..64 防 HDR 火点。
pub fn parse_hdr_rgbe(bytes: &[u8]) -> Result<(usize, usize, Vec<[f32; 3]>), String> {
    let mut pos = 0usize;
    let mut first = true;
    let mut format_ok = false;
    loop {
        let start = pos;
        while pos < bytes.len() && bytes[pos] != b'\n' {
            pos += 1;
        }
        if pos >= bytes.len() {
            return Err("HDR 头不完整（缺少空行 / 分辨率行）".into());
        }
        let mut line = &bytes[start..pos];
        if line.last() == Some(&b'\r') {
            line = &line[..line.len() - 1];
        }
        pos += 1;
        if first {
            first = false;
            if !(line.starts_with(b"#?RADIANCE") || line.starts_with(b"#?RGBE")) {
                return Err("不是 Radiance .hdr（缺少 #?RADIANCE 头）".into());
            }
            continue;
        }
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix(b"FORMAT=") {
            let v = String::from_utf8_lossy(v);
            let v = v.trim();
            if v == "32-bit_rle_rgbe" || v == "32-bit_rle_xyze" {
                format_ok = true;
            } else {
                return Err(format!("不支持的 HDR 像素格式：{v}"));
            }
        }
    }
    if !format_ok {
        return Err("HDR 缺少 FORMAT=32-bit_rle_rgbe".into());
    }
    // 分辨率行：-Y H +X W（+Y 时上下翻转）
    let start = pos;
    while pos < bytes.len() && bytes[pos] != b'\n' {
        pos += 1;
    }
    let mut res = &bytes[start..pos.min(bytes.len())];
    if res.last() == Some(&b'\r') {
        res = &res[..res.len() - 1];
    }
    if pos < bytes.len() {
        pos += 1;
    }
    let res_txt = String::from_utf8_lossy(res);
    let parts: Vec<&str> = res_txt.split_whitespace().collect();
    if parts.len() != 4 {
        return Err("HDR 分辨率行格式不对".into());
    }
    let parse_dim = |s: &str| s.parse::<usize>().map_err(|_| "HDR 分辨率数字无效".to_string());
    let (flip, h, w) = match (parts[0], parts[2]) {
        ("-Y", "+X") => (false, parse_dim(parts[1])?, parse_dim(parts[3])?),
        ("+Y", "+X") => (true, parse_dim(parts[1])?, parse_dim(parts[3])?),
        _ => return Err("只支持 -Y H +X W（或 +Y H +X W）的等距柱状 HDR".into()),
    };
    if w == 0 || h == 0 || w > 16384 || h > 16384 || w.saturating_mul(h) > 32_000_000 {
        return Err(format!("HDR 尺寸不支持：{w}×{h}"));
    }
    let mut px = vec![[0.0f32; 3]; w * h];
    let mut row_buf = vec![0u8; w * 4];
    for y in 0..h {
        let dst_y = if flip { h - 1 - y } else { y };
        if pos + 4 > bytes.len() {
            return Err("HDR 像素数据截断".into());
        }
        let is_new_rle = bytes[pos] == 2
            && bytes[pos + 1] == 2
            && w >= 8
            && w <= 32767
            && (((bytes[pos + 2] as usize) << 8) | bytes[pos + 3] as usize) == w;
        if is_new_rle {
            pos += 4;
            for ch in 0..4 {
                let mut x = 0usize;
                while x < w {
                    if pos >= bytes.len() {
                        return Err("HDR RLE 数据截断".into());
                    }
                    let code = bytes[pos] as usize;
                    pos += 1;
                    if code > 128 {
                        let cnt = code - 128;
                        if pos >= bytes.len() || x + cnt > w {
                            return Err("HDR RLE 游程越界".into());
                        }
                        let v = bytes[pos];
                        pos += 1;
                        for k in 0..cnt {
                            row_buf[(x + k) * 4 + ch] = v;
                        }
                        x += cnt;
                    } else {
                        let cnt = code;
                        if cnt == 0 || pos + cnt > bytes.len() || x + cnt > w {
                            return Err("HDR RLE 字面量越界".into());
                        }
                        for k in 0..cnt {
                            row_buf[(x + k) * 4 + ch] = bytes[pos + k];
                        }
                        pos += cnt;
                        x += cnt;
                    }
                }
            }
        } else {
            if bytes[pos] == 1 && bytes[pos + 1] == 1 && bytes[pos + 2] == 1 {
                return Err("不支持旧式 RGBE RLE，请用标准 Radiance .hdr".into());
            }
            let need = w * 4;
            if pos + need > bytes.len() {
                return Err("HDR 像素数据截断".into());
            }
            row_buf.copy_from_slice(&bytes[pos..pos + need]);
            pos += need;
        }
        for x in 0..w {
            let e = row_buf[x * 4 + 3];
            let c = if e == 0 {
                [0.0f32; 3]
            } else {
                let f = 2.0f32.powi(e as i32 - 136);
                [
                    (row_buf[x * 4] as f32 * f).clamp(0.0, 64.0),
                    (row_buf[x * 4 + 1] as f32 * f).clamp(0.0, 64.0),
                    (row_buf[x * 4 + 2] as f32 * f).clamp(0.0, 64.0),
                ]
            };
            px[dst_y * w + x] = c;
        }
    }
    Ok((w, h, px))
}

impl EnvMap {
    /// 从磁盘读 .hdr 并建好 mip 链与辐照度图。
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("读取失败：{e}"))?;
        if bytes.len() > 256 * 1024 * 1024 {
            return Err("HDR 文件超过 256 MB".into());
        }
        let (w, h, px) = parse_hdr_rgbe(&bytes)?;
        Ok(Self::from_rgb(w, h, px))
    }

    /// 从线性 RGB 像素建环境：大于 1024×512 先做整数倍盒式降采样，再建 mip 链与辐照度图。
    pub fn from_rgb(mut w: usize, mut h: usize, mut px: Vec<[f32; 3]>) -> Self {
        if w == 0 || h == 0 || px.len() < w * h {
            return Self {
                mips: vec![(1, 1, vec![[0.0; 3]])],
                irr_w: 1,
                irr_h: 1,
                irr: vec![[0.0; 3]],
                peak: 0.0,
            };
        }
        px.truncate(w * h);
        if w > 1024 || h > 512 {
            let f = ((w + 1023) / 1024).max((h + 511) / 512).max(1);
            if f > 1 {
                let nw = (w / f).max(1);
                let nh = (h / f).max(1);
                let mut out = vec![[0.0f32; 3]; nw * nh];
                for y in 0..nh {
                    for x in 0..nw {
                        let mut acc = [0.0f32; 3];
                        let mut cnt = 0.0f32;
                        for dy in 0..f {
                            let sy = (y * f + dy).min(h - 1);
                            for dx in 0..f {
                                let sx = (x * f + dx).min(w - 1);
                                let c = px[sy * w + sx];
                                for k in 0..3 {
                                    acc[k] += c[k];
                                }
                                cnt += 1.0;
                            }
                        }
                        out[y * nw + x] = [acc[0] / cnt, acc[1] / cnt, acc[2] / cnt];
                    }
                }
                w = nw;
                h = nh;
                px = out;
            }
        }
        let mut peak = 0.0f32;
        for c in &px {
            for k in 0..3 {
                if c[k].is_finite() {
                    peak = peak.max(c[k]);
                }
            }
        }
        // mip 链：每层 2×2 盒式下采样，直到 16×16 或 7 层。
        let mut mips: Vec<(usize, usize, Vec<[f32; 3]>)> = Vec::new();
        mips.push((w, h, px));
        while mips.len() < 7 {
            let (cw, ch, cpx) = mips.last().unwrap();
            if *cw <= 16 && *ch <= 16 {
                break;
            }
            let nw = (*cw / 2).max(1);
            let nh = (*ch / 2).max(1);
            let mut npx = vec![[0.0f32; 3]; nw * nh];
            for y in 0..nh {
                for x in 0..nw {
                    let x0 = (x * 2).min(cw - 1);
                    let x1 = (x * 2 + 1).min(cw - 1);
                    let y0 = (y * 2).min(ch - 1);
                    let y1 = (y * 2 + 1).min(ch - 1);
                    let a = cpx[y0 * *cw + x0];
                    let b = cpx[y0 * *cw + x1];
                    let c = cpx[y1 * *cw + x0];
                    let d = cpx[y1 * *cw + x1];
                    npx[y * nw + x] = [
                        (a[0] + b[0] + c[0] + d[0]) * 0.25,
                        (a[1] + b[1] + c[1] + d[1]) * 0.25,
                        (a[2] + b[2] + c[2] + d[2]) * 0.25,
                    ];
                }
            }
            mips.push((nw, nh, npx));
        }
        // 辐照度图：32×16 方向格，每格余弦积分基图。
        let (iw, ih) = (32usize, 16usize);
        let mut irr = vec![[0.0f32; 3]; iw * ih];
        {
            let (bw, bh, bpx) = &mips[0];
            for y in 0..ih {
                for x in 0..iw {
                    let u = (x as f32 + 0.5) / iw as f32;
                    let v = (y as f32 + 0.5) / ih as f32;
                    let n = env_uv_to_dir(u, v);
                    irr[y * iw + x] = env_integrate_diffuse(bpx, *bw, *bh, n);
                }
            }
        }
        Self {
            mips,
            irr_w: iw,
            irr_h: ih,
            irr,
            peak,
        }
    }

    /// 基图尺寸（显示用）。
    pub fn dims(&self) -> (usize, usize) {
        (self.mips[0].0, self.mips[0].1)
    }

    /// 天空背景采样：方向 → 基图双线性颜色。
    pub fn sample_dir(&self, dir: [f32; 3]) -> [f32; 3] {
        let (u, v) = env_dir_to_uv(dir);
        let (w, h, px) = &self.mips[0];
        env_bilinear(px, *w, *h, u, v)
    }

    /// 漫反射环境辐照（法线 → 辐照度图双线性）。
    pub fn irradiance(&self, n: [f32; 3]) -> [f32; 3] {
        let (u, v) = env_dir_to_uv(n);
        env_bilinear(&self.irr, self.irr_w, self.irr_h, u, v)
    }

    /// 高光环境反射：按粗糙度在预滤波 mip 链上取层（相邻两层线性混合）。
    pub fn specular(&self, dir: [f32; 3], roughness: f32) -> [f32; 3] {
        let (u, v) = env_dir_to_uv(dir);
        let ro = roughness.clamp(0.0, 1.0);
        let last = self.mips.len() - 1;
        let lod = ro * last as f32;
        let l0 = (lod.floor() as usize).min(last);
        let l1 = (l0 + 1).min(last);
        let t = lod - l0 as f32;
        let (w0, h0, p0) = &self.mips[l0];
        let (w1, h1, p1) = &self.mips[l1];
        let c0 = env_bilinear(p0, *w0, *h0, u, v);
        let c1 = env_bilinear(p1, *w1, *h1, u, v);
        [
            c0[0] + (c1[0] - c0[0]) * t,
            c0[1] + (c1[1] - c0[1]) * t,
            c0[2] + (c1[2] - c0[2]) * t,
        ]
    }
}

fn blur_h(src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize, r: i32) {
    let norm = 1.0 / (2 * r + 1) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f32; 3];
            for dx in -r..=r {
                let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                let c = src[y * w + sx];
                for k in 0..3 {
                    acc[k] += c[k];
                }
            }
            dst[y * w + x] = [acc[0] * norm, acc[1] * norm, acc[2] * norm];
        }
    }
}

fn blur_v(src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize, r: i32) {
    let norm = 1.0 / (2 * r + 1) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f32; 3];
            for dy in -r..=r {
                let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                let c = src[sy * w + x];
                for k in 0..3 {
                    acc[k] += c[k];
                }
            }
            dst[y * w + x] = [acc[0] * norm, acc[1] * norm, acc[2] * norm];
        }
    }
}

/// 线性 HDR（RGB f32）+ 深度掩码 → 后处理成 RGBA8（sRGB）。
/// 纯函数，供 `render_pixels_subset` 调用，也方便单测直接喂合成像素验证曝光 / 泛光 / 背景。
#[allow(dead_code)]
pub fn post_process(
    hdr: &[f32],
    depth: &[f32],
    w: u32,
    h: u32,
    settings: &RenderSettings,
) -> Vec<u8> {
    post_process_impl(hdr, depth, w, h, settings, false)
}

/// v0.85.0：`env_bg = true` 表示背景像素已经预填了 HDRI 天空辐射（`hdr`），
/// 后处理直接把它当不透明背景做曝光 / 泛光 / 暗角 / 色调映射，不再用渐变背景。
/// v0.91.0：三大全屏循环（曝光 / 泛光降采样与合成 / 暗角色调映射）按行带多线程；输出与单线程逐字节一致。
fn post_process_impl(
    hdr: &[f32],
    depth: &[f32],
    w: u32,
    h: u32,
    settings: &RenderSettings,
    env_bg: bool,
) -> Vec<u8> {
    let s = settings.clone().sanitized();
    let bg_active = s.bg != 0 || env_bg;
    let w = w as usize;
    let h = h as usize;
    let n = w * h;
    if n == 0 || hdr.len() < n * 3 || depth.len() < n {
        return Vec::new();
    }
    let n_threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let bands = n_threads.min(h).max(1);
    let rows_per = (h + bands - 1) / bands;
    let mut img = vec![[0.0f32; 3]; n];
    // 1) 曝光 + 背景（mask 等价于 depth[i] > 0，不再单独存 bool 数组）。
    {
        let sref = &s;
        let hdr_in: &[f32] = hdr;
        let depth_in: &[f32] = depth;
        std::thread::scope(|scope| {
            for (bi, chunk) in img.chunks_mut(rows_per * w).enumerate() {
                let yb = bi * rows_per;
                let rows = chunk.len() / w;
                scope.spawn(move || {
                    for row in 0..rows {
                        let y = yb + row;
                        let ty = if h > 1 { y as f32 / (h - 1) as f32 } else { 0.0 };
                        let bg = bg_color(sref.bg, ty);
                        for x in 0..w {
                            let i = y * w + x;
                            let geom = depth_in[i] > 0.0;
                            let mut c = if geom {
                                let o = i * 3;
                                [
                                    hdr_in[o] * sref.exposure,
                                    hdr_in[o + 1] * sref.exposure,
                                    hdr_in[o + 2] * sref.exposure,
                                ]
                            } else if env_bg {
                                let o = i * 3;
                                [
                                    hdr_in[o] * sref.exposure,
                                    hdr_in[o + 1] * sref.exposure,
                                    hdr_in[o + 2] * sref.exposure,
                                ]
                            } else if sref.bg != 0 {
                                [bg[0] * sref.exposure, bg[1] * sref.exposure, bg[2] * sref.exposure]
                            } else {
                                [0.0, 0.0, 0.0]
                            };
                            for k in 0..3 {
                                if !c[k].is_finite() {
                                    c[k] = 0.0;
                                }
                                c[k] = c[k].max(0.0);
                            }
                            chunk[row * w + x] = c;
                        }
                    }
                });
            }
        });
    }
    // 2) 泛光：只取几何像素超过阈值的部分 → 1/4 分辨率 → 两次盒式模糊 → 双线性叠加。
    if s.bloom > 0.001 {
        let qw = (w + 3) / 4;
        let qh = (h + 3) / 4;
        if qw > 0 && qh > 0 {
            let mut small = vec![[0.0f32; 3]; qw * qh];
            {
                let sref = &s;
                let depth_in: &[f32] = depth;
                let img_in: &[[f32; 3]] = &img;
                let qbands = n_threads.min(qh).max(1);
                let qrows = (qh + qbands - 1) / qbands;
                std::thread::scope(|scope| {
                    for (bi, chunk) in small.chunks_mut(qrows * qw).enumerate() {
                        let qy0 = bi * qrows;
                        let rows = chunk.len() / qw;
                        scope.spawn(move || {
                            for row in 0..rows {
                                let qy = qy0 + row;
                                for qx in 0..qw {
                                    let mut acc = [0.0f32; 3];
                                    let mut cnt = 0.0f32;
                                    for by in 0..4 {
                                        let y = qy * 4 + by;
                                        if y >= h {
                                            break;
                                        }
                                        for bx in 0..4 {
                                            let x = qx * 4 + bx;
                                            if x >= w {
                                                break;
                                            }
                                            let i = y * w + x;
                                            if depth_in[i] > 0.0 {
                                                for k in 0..3 {
                                                    acc[k] += (img_in[i][k] - sref.bloom_threshold).max(0.0);
                                                }
                                            }
                                            cnt += 1.0;
                                        }
                                    }
                                    let inv = if cnt > 0.0 { 1.0 / cnt } else { 0.0 };
                                    chunk[row * qw + qx] =
                                        [acc[0] * inv, acc[1] * inv, acc[2] * inv];
                                }
                            }
                        });
                    }
                });
            }
            let mut tmp = vec![[0.0f32; 3]; qw * qh];
            for _ in 0..2 {
                blur_h(&small, &mut tmp, qw, qh, 3);
                blur_v(&tmp, &mut small, qw, qh, 3);
            }
            let sref = &s;
            let depth_in: &[f32] = depth;
            let small_ref: &[[f32; 3]] = &small;
            std::thread::scope(|scope| {
                for (bi, chunk) in img.chunks_mut(rows_per * w).enumerate() {
                    let yb = bi * rows_per;
                    let rows = chunk.len() / w;
                    scope.spawn(move || {
                        for row in 0..rows {
                            let y = yb + row;
                            for x in 0..w {
                                let i = y * w + x;
                                if !(depth_in[i] > 0.0) && !bg_active {
                                    continue;
                                }
                                let fx = (x as f32 + 0.5) / 4.0 - 0.5;
                                let fy = (y as f32 + 0.5) / 4.0 - 0.5;
                                let ix0 = fx.floor() as i32;
                                let iy0 = fy.floor() as i32;
                                let tx = fx - ix0 as f32;
                                let ty = fy - iy0 as f32;
                                let g = |ix: i32, iy: i32| -> [f32; 3] {
                                    if ix < 0 || iy < 0 || ix >= qw as i32 || iy >= qh as i32 {
                                        [0.0; 3]
                                    } else {
                                        small_ref[iy as usize * qw + ix as usize]
                                    }
                                };
                                let c00 = g(ix0, iy0);
                                let c10 = g(ix0 + 1, iy0);
                                let c01 = g(ix0, iy0 + 1);
                                let c11 = g(ix0 + 1, iy0 + 1);
                                let cell = &mut chunk[row * w + x];
                                for k in 0..3 {
                                    let top = c00[k] + (c10[k] - c00[k]) * tx;
                                    let bot = c01[k] + (c11[k] - c01[k]) * tx;
                                    cell[k] += (top + (bot - top) * ty) * sref.bloom;
                                }
                            }
                        }
                    });
                }
            });
        }
    }
    // 3) 暗角 → 色调映射 → sRGB8。
    let mut out = vec![0u8; n * 4];
    {
        let sref = &s;
        let depth_in: &[f32] = depth;
        let img_ref: &[[f32; 3]] = &img;
        std::thread::scope(|scope| {
            for (bi, chunk) in out.chunks_mut(rows_per * w * 4).enumerate() {
                let yb = bi * rows_per;
                let rows = chunk.len() / (w * 4);
                scope.spawn(move || {
                    for row in 0..rows {
                        let y = yb + row;
                        for x in 0..w {
                            let i = y * w + x;
                            let opaque = depth_in[i] > 0.0 || bg_active;
                            if !opaque {
                                continue;
                            }
                            let mut c = img_ref[i];
                            if sref.vignette > 0.0 && w > 1 && h > 1 {
                                let nx = (x as f32 / (w - 1) as f32) * 2.0 - 1.0;
                                let ny = (y as f32 / (h - 1) as f32) * 2.0 - 1.0;
                                let d = ((nx * nx * 0.85 + ny * ny).sqrt() / 1.35).min(1.0);
                                let f = 1.0 - sref.vignette * d * d;
                                for k in 0..3 {
                                    c[k] *= f;
                                }
                            }
                            for k in 0..3 {
                                c[k] = if sref.tonemap {
                                    tonemap(c[k])
                                } else {
                                    c[k].clamp(0.0, 1.0)
                                };
                            }
                            let o = row * w * 4 + x * 4;
                            chunk[o] = lin_to_srgb8(c[0]);
                            chunk[o + 1] = lin_to_srgb8(c[1]);
                            chunk[o + 2] = lin_to_srgb8(c[2]);
                            chunk[o + 3] = 255;
                        }
                    }
                });
            }
        });
    }
    out
}

/// 屏幕空间环境光遮蔽（v0.82.0）：拿深度（invz）和视空间法线逐像素做 12 样本半球采样，
/// 按深度遮挡累积环境光遮蔽，3×3 模糊后用 `ao_w`（非自发光权重）乘进线性 HDR。
/// 全分辨率、按行带多线程；纯函数（只改 `hdr`），方便单测喂合成深度缓冲。
fn apply_ssao(
    hdr: &mut [f32],
    depth: &[f32],
    normals: &[f32],
    ao_w: &[f32],
    w: u32,
    h: u32,
    strength: f32,
) {
    let w = w as usize;
    let h = h as usize;
    let n = w * h;
    if n == 0 || w < 2 || h < 2 || hdr.len() < n * 3 || depth.len() < n || normals.len() < n * 3 {
        return;
    }
    let wf = w as f32;
    let hf = h as f32;
    let aspect = (wf / hf).max(0.05);
    // 12 个半球样本（切向圆盘 + 法线朝外），半径由近到远。
    let mut kernel = [[0.0f32; 3]; 12];
    for (i, k) in kernel.iter_mut().enumerate() {
        let t = (i as f32 + 0.5) / 12.0;
        let phi = i as f32 * 2.399_963;
        let z = 0.25 + 0.75 * t;
        let xy = (1.0 - z * z).max(0.0).sqrt();
        let s = 0.35 + 0.65 * t;
        *k = [phi.cos() * xy * s, phi.sin() * xy * s, z * s];
    }
    let n_threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let bands = n_threads.min(h).max(1);
    let band_rows = (h + bands - 1) / bands;

    // 1) 原始 AO：1 = 完全受光，0 = 完全被挡（背景保持 1）。
    let mut ao_raw = vec![1.0f32; n];
    std::thread::scope(|scope| {
        for (bi, chunk) in ao_raw.chunks_mut(band_rows * w).enumerate() {
            let y0 = bi * band_rows;
            let rows = chunk.len() / w;
            scope.spawn(move || {
                for row in 0..rows {
                    let y = y0 + row;
                    let v = (y as f32 + 0.5) / hf;
                    let ndcy = (1.0 - v * 2.0) * TAN_HALF_FOV;
                    for x in 0..w {
                        let i = y * w + x;
                        let d = depth[i];
                        if d <= 0.0 {
                            continue;
                        }
                        let z = 1.0 / d;
                        let no = i * 3;
                        let nx = normals[no];
                        let ny = normals[no + 1];
                        let nz = normals[no + 2];
                        let nl = (nx * nx + ny * ny + nz * nz).sqrt();
                        if !nl.is_finite() || nl < 0.5 {
                            continue;
                        }
                        let n = [nx / nl, ny / nl, nz / nl];
                        let u = (x as f32 + 0.5) / wf;
                        let p = [
                            (u * 2.0 - 1.0) * TAN_HALF_FOV * aspect * z,
                            ndcy * z,
                            z,
                        ];
                        let radius = (z * 0.018).clamp(150.0, 1600.0);
                        let bias = (radius * 0.035).max(2.0);
                        // 每像素伪随机旋转采样盘，消除带状重复。
                        let mut hash = (x as u32)
                            .wrapping_mul(374_761_393)
                            .wrapping_add((y as u32).wrapping_mul(668_265_263));
                        hash = (hash ^ (hash >> 13)).wrapping_mul(1_274_126_177);
                        let ang = ((hash & 0xffff) as f32 / 65535.0) * std::f32::consts::TAU;
                        let rv = [ang.cos(), ang.sin(), 0.0];
                        let dn = rv[0] * n[0] + rv[1] * n[1] + rv[2] * n[2];
                        let mut t = [rv[0] - n[0] * dn, rv[1] - n[1] * dn, rv[2] - n[2] * dn];
                        let tl = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
                        if tl < 1e-4 {
                            t = [1.0, 0.0, 0.0];
                        } else {
                            t = [t[0] / tl, t[1] / tl, t[2] / tl];
                        }
                        let b = [
                            n[1] * t[2] - n[2] * t[1],
                            n[2] * t[0] - n[0] * t[2],
                            n[0] * t[1] - n[1] * t[0],
                        ];
                        let mut occ = 0.0f32;
                        for kk in kernel.iter() {
                            let dir = [
                                t[0] * kk[0] + b[0] * kk[1] + n[0] * kk[2],
                                t[1] * kk[0] + b[1] * kk[1] + n[1] * kk[2],
                                t[2] * kk[0] + b[2] * kk[1] + n[2] * kk[2],
                            ];
                            let sp = [
                                p[0] + dir[0] * radius,
                                p[1] + dir[1] * radius,
                                p[2] + dir[2] * radius,
                            ];
                            if sp[2] <= NEAR_MM {
                                continue;
                            }
                            let su = ((sp[0] / (sp[2] * TAN_HALF_FOV * aspect)) * 0.5 + 0.5) * wf;
                            let sv = (0.5 - (sp[1] / (sp[2] * TAN_HALF_FOV)) * 0.5) * hf;
                            if su < 0.0 || sv < 0.0 || su >= wf || sv >= hf {
                                continue;
                            }
                            let si = sv as usize * w + su as usize;
                            let sd = depth[si];
                            if sd <= 0.0 {
                                continue;
                            }
                            let sz = 1.0 / sd;
                            let diff = sp[2] - sz;
                            if diff > bias {
                                let range = 1.0 - ((diff - bias) / radius).clamp(0.0, 1.0);
                                occ += range;
                            }
                        }
                        chunk[row * w + x] = (1.0 - occ / 12.0 * 2.4).clamp(0.0, 1.0);
                    }
                }
            });
        }
    });

    // 2) 3×3 盒式模糊（消采样噪点；背景保持 1，不往场景边缘涂黑）。
    let mut ao_blur = vec![1.0f32; n];
    std::thread::scope(|scope| {
        for (bi, chunk) in ao_blur.chunks_mut(band_rows * w).enumerate() {
            let y0 = bi * band_rows;
            let rows = chunk.len() / w;
            let raw = &ao_raw;
            scope.spawn(move || {
                for row in 0..rows {
                    let y = y0 + row;
                    for x in 0..w {
                        let i = y * w + x;
                        if depth[i] <= 0.0 {
                            continue;
                        }
                        let mut sum = 0.0f32;
                        for dy in -1..=1 {
                            let yy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                            for dx in -1..=1 {
                                let xx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                                sum += raw[yy * w + xx];
                            }
                        }
                        chunk[row * w + x] = sum / 9.0;
                    }
                }
            });
        }
    });

    // 3) 按非自发光权重乘进 HDR：自发光水晶（ao_w≈0）不受影响。
    for i in 0..n {
        if depth[i] <= 0.0 {
            continue;
        }
        let wt = ao_w.get(i).copied().unwrap_or(1.0).clamp(0.0, 1.0);
        if wt <= 0.001 {
            continue;
        }
        let f = 1.0 - strength * (1.0 - ao_blur[i]) * wt;
        let o = i * 3;
        hdr[o] *= f;
        hdr[o + 1] *= f;
        hdr[o + 2] *= f;
    }
}

/// 屏幕空间反射（v0.86.0）：对光滑 / 金属表面（`gloss` 每像素 [roughness, metallic]）按视空间
/// 法线算反射向量，在深度缓冲里沿屏幕空间步进（最多 44 步、步长每步 ×1.07）；命中场景几何就把
/// 命中处 HDR 颜色（3×3 平滑）按「强度 × (1−粗糙度)² × Fresnel × 屏幕边缘 / 距离渐隐」权重
/// 混入原像素（`hdr = hdr·(1−w) + 反射色·w`），替代原天空反射。粗糙度 > 0.8 不参与。
/// 全分辨率、按行带多线程；纯函数（只改 `hdr`），方便单测喂合成深度缓冲。
fn apply_ssr(
    hdr: &mut [f32],
    depth: &[f32],
    normals: &[f32],
    gloss: &[f32],
    w: u32,
    h: u32,
    strength: f32,
) {
    let w = w as usize;
    let h = h as usize;
    let n = w * h;
    if n == 0
        || w < 3
        || h < 3
        || hdr.len() < n * 3
        || depth.len() < n
        || normals.len() < n * 3
        || gloss.len() < n * 2
    {
        return;
    }
    let wf = w as f32;
    let hf = h as f32;
    let aspect = (wf / hf).max(0.05);
    let tan = TAN_HALF_FOV;
    let s_ssr = strength.clamp(0.0, 1.0);
    // 每像素 4 通道：rgb = 反射色 × 权重（已乘权重），a = 权重（0 = 没命中）。
    let mut refl = vec![[0.0f32; 4]; n];
    let n_threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let bands = n_threads.min(h).max(1);
    let band_rows = (h + bands - 1) / bands;
    {
        let hdr_in: &[f32] = hdr;
        std::thread::scope(|scope| {
            for (bi, chunk) in refl.chunks_mut(band_rows * w).enumerate() {
                let y0 = bi * band_rows;
                let rows = chunk.len() / w;
                scope.spawn(move || {
                    for row in 0..rows {
                        let y = y0 + row;
                        let v = (y as f32 + 0.5) / hf;
                        let ndcy = (1.0 - v * 2.0) * tan;
                        for x in 0..w {
                            let i = y * w + x;
                            let d = depth[i];
                            if d <= 0.0 {
                                continue;
                            }
                            let gi = i * 2;
                            let ro = gloss[gi].clamp(0.0, 1.0);
                            if ro > 0.8 {
                                continue;
                            }
                            let mo = gloss[gi + 1].clamp(0.0, 1.0);
                            let no = i * 3;
                            let nx = normals[no];
                            let ny = normals[no + 1];
                            let nz = normals[no + 2];
                            let nl = (nx * nx + ny * ny + nz * nz).sqrt();
                            if !nl.is_finite() || nl < 0.5 {
                                continue;
                            }
                            let mut nrm = [nx / nl, ny / nl, nz / nl];
                            let z = 1.0 / d;
                            let u = (x as f32 + 0.5) / wf;
                            let p = [
                                (u * 2.0 - 1.0) * tan * aspect * z,
                                ndcy * z,
                                z,
                            ];
                            let pl = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-6);
                            // 视空间里相机看 +Z，表面法线朝相机（分量多为 −Z）；
                            // 统一成朝相机一侧（与 SSAO 的 +n 半球约定一致）。
                            let vdir = [-p[0] / pl, -p[1] / pl, -p[2] / pl];
                            let mut ndv = nrm[0] * vdir[0] + nrm[1] * vdir[1] + nrm[2] * vdir[2];
                            if ndv < 0.0 {
                                nrm = [-nrm[0], -nrm[1], -nrm[2]];
                                ndv = -ndv;
                            }
                            ndv = ndv.clamp(0.0, 1.0);
                            // 反射向量 R = 2(N·V)N − V（V = 表面→眼睛）。
                            let r = [
                                2.0 * ndv * nrm[0] - vdir[0],
                                2.0 * ndv * nrm[1] - vdir[1],
                                2.0 * ndv * nrm[2] - vdir[2],
                            ];
                            // 反射朝屏幕外（背离相机）→ 屏幕里追不到，交给环境贴图。
                            if r[2] > -0.06 {
                                continue;
                            }
                            // Schlick Fresnel：f0 用金属度近似（金属 0.45 / 非金属 0.04）。
                            let f0 = 0.04 * (1.0 - mo) + 0.45 * mo;
                            let fres = f0 + (1.0 - f0) * (1.0 - ndv).powi(5);
                            let base_w =
                                s_ssr * (1.0 - ro).powi(2) * (0.40 + 0.60 * (fres * 2.2).min(1.0));
                            // 太弱（粗糙面 / 正对视角的非金属）省掉一遍步进。
                            if base_w < 0.006 {
                                continue;
                            }
                            let eps = (z * 0.004).max(1.0);
                            let start = [
                                p[0] + nrm[0] * eps,
                                p[1] + nrm[1] * eps,
                                p[2] + nrm[2] * eps,
                            ];
                            // 每像素确定性抖动第一步，打散步进条纹。
                            let mut hash = (x as u32)
                                .wrapping_mul(374_761_393)
                                .wrapping_add((y as u32).wrapping_mul(668_265_263));
                            hash = (hash ^ (hash >> 13)).wrapping_mul(1_274_126_177);
                            let jitter = ((hash >> 8) & 0xff) as f32 / 255.0;
                            let mut step = (z * 0.005).max(1.0);
                            let max_t = (z * 2.5).max(400.0);
                            let mut t = step * (0.30 + 0.70 * jitter);
                            let mut q = [
                                start[0] + r[0] * t,
                                start[1] + r[1] * t,
                                start[2] + r[2] * t,
                            ];
                            let mut hit: Option<(usize, usize, f32)> = None;
                            for _ in 0..44 {
                                if q[2] <= 0.5 || t > max_t {
                                    break;
                                }
                                let invq = 1.0 / q[2];
                                let sx = ((q[0] * invq / (tan * aspect)) * 0.5 + 0.5) * wf;
                                let sy = (0.5 - (q[1] * invq / tan) * 0.5) * hf;
                                if sx < 0.0 || sy < 0.0 || sx >= wf - 1.0 || sy >= hf - 1.0 {
                                    break;
                                }
                                let ix = sx as usize;
                                let iy = sy as usize;
                                let ds = depth[iy * w + ix];
                                if ds > 0.0 {
                                    let zs = 1.0 / ds;
                                    let diff = q[2] - zs;
                                    if diff > 0.0 {
                                        let thick = (zs * 0.05).max(2.0);
                                        if diff < thick {
                                            hit = Some((ix, iy, 1.0 - t / max_t));
                                            break;
                                        }
                                        // 穿到近处物体身后 → 被遮挡，停止。
                                        break;
                                    }
                                }
                                step *= 1.07;
                                t += step;
                                q = [
                                    start[0] + r[0] * t,
                                    start[1] + r[1] * t,
                                    start[2] + r[2] * t,
                                ];
                            }
                            let Some((hx, hy, fade_t)) = hit else {
                                continue;
                            };
                            // 屏幕边缘渐隐，避免硬截断。
                            let edge = (hx as f32)
                                .min((w - 1 - hx) as f32)
                                .min(hy as f32)
                                .min((h - 1 - hy) as f32);
                            let edge_k = (edge / (0.06 * wf.min(hf)).max(1.0)).clamp(0.0, 1.0);
                            let dist_k = (fade_t * 1.5).clamp(0.0, 1.0);
                            let weight =
                                (base_w * edge_k * (0.35 + 0.65 * dist_k)).clamp(0.0, 0.9);
                            if weight < 0.004 {
                                continue;
                            }
                            // 命中处 3×3 取平均，压低镜面采样噪点。
                            let mut acc = [0.0f32; 3];
                            let mut cnt = 0.0f32;
                            for oy in -1i32..=1 {
                                for ox in -1i32..=1 {
                                    let cx = (hx as i32 + ox).clamp(0, w as i32 - 1) as usize;
                                    let cy = (hy as i32 + oy).clamp(0, h as i32 - 1) as usize;
                                    let k = cy * w + cx;
                                    if depth[k] <= 0.0 {
                                        continue;
                                    }
                                    acc[0] += hdr_in[k * 3];
                                    acc[1] += hdr_in[k * 3 + 1];
                                    acc[2] += hdr_in[k * 3 + 2];
                                    cnt += 1.0;
                                }
                            }
                            if cnt < 1.0 {
                                continue;
                            }
                            let inv = weight / cnt;
                            chunk[row * w + x] =
                                [acc[0] * inv, acc[1] * inv, acc[2] * inv, weight];
                        }
                    }
                });
            }
        });
    }
    // 混合：hdr = hdr·(1 − w) + 反射色·w。
    for i in 0..n {
        let a = refl[i][3];
        if a > 0.0 {
            let o = i * 3;
            for k in 0..3 {
                hdr[o + k] = hdr[o + k] * (1.0 - a) + refl[i][k];
            }
        }
    }
}

// ─────────────────────────── CPU 光线追踪（v0.93.0） ───────────────────────────

/// BVH 节点：`count > 0` 为叶子（指向 `tris[start..start+count]`），否则是内部节点（`left` / `right`）。
#[derive(Clone, Copy)]
struct BvhNode {
    min: [f32; 3],
    max: [f32; 3],
    left: u32,
    right: u32,
    start: u32,
    count: u32,
}

#[derive(Clone, Copy)]
struct RtHit {
    t: f32,
    tri: u32,
    u: f32,
    v: f32,
}

/// 世界三角形 BVH（中位数划分，叶子 ≤ 4 三角形），供 CPU 光追反射使用。
struct RtBvh {
    nodes: Vec<BvhNode>,
    tris: Vec<RTri>,
}

impl RtBvh {
    fn build(tris: &[RTri]) -> Option<Self> {
        if tris.is_empty() {
            return None;
        }
        let mut order: Vec<RTri> = tris.to_vec();
        let mut nodes: Vec<BvhNode> = Vec::with_capacity(order.len() * 2 + 1);
        fn bounds(tris: &[RTri]) -> ([f32; 3], [f32; 3]) {
            let mut mn = [f32::INFINITY; 3];
            let mut mx = [f32::NEG_INFINITY; 3];
            for t in tris {
                for p in t.p {
                    for k in 0..3 {
                        mn[k] = mn[k].min(p[k]);
                        mx[k] = mx[k].max(p[k]);
                    }
                }
            }
            (
                [mn[0] - 0.5, mn[1] - 0.5, mn[2] - 0.5],
                [mx[0] + 0.5, mx[1] + 0.5, mx[2] + 0.5],
            )
        }
        fn build_node(tris: &mut [RTri], nodes: &mut Vec<BvhNode>, start: usize, end: usize) -> u32 {
            let (mn, mx) = bounds(&tris[start..end]);
            let idx = nodes.len() as u32;
            let count = end - start;
            nodes.push(BvhNode {
                min: mn,
                max: mx,
                left: 0,
                right: 0,
                start: start as u32,
                count: count as u32,
            });
            if count <= 4 {
                return idx;
            }
            let mut axis = 0usize;
            let mut ext = -1.0f32;
            for k in 0..3 {
                let e = mx[k] - mn[k];
                if e > ext {
                    ext = e;
                    axis = k;
                }
            }
            let mid = start + count / 2;
            tris[start..end].sort_by(|a, b| {
                let ca = a.p[0][axis] + a.p[1][axis] + a.p[2][axis];
                let cb = b.p[0][axis] + b.p[1][axis] + b.p[2][axis];
                ca.total_cmp(&cb)
            });
            let left = build_node(tris, nodes, start, mid);
            let right = build_node(tris, nodes, mid, end);
            let n = &mut nodes[idx as usize];
            n.left = left;
            n.right = right;
            n.count = 0;
            idx
        }
        let n = order.len();
        build_node(&mut order, &mut nodes, 0, n);
        Some(Self {
            nodes,
            tris: order,
        })
    }

    /// 最近命中：`tmin` 到 `tmax` 之间，Möller–Trumbore 三角形求交 + 显式栈 BVH 遍历。
    fn intersect(&self, o: [f32; 3], d: [f32; 3], tmin: f32, tmax: f32) -> Option<RtHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = [
            if d[0].abs() > 1e-9 { 1.0 / d[0] } else { 1e30 },
            if d[1].abs() > 1e-9 { 1.0 / d[1] } else { 1e30 },
            if d[2].abs() > 1e-9 { 1.0 / d[2] } else { 1e30 },
        ];
        let mut best_t = tmax;
        let mut hit: Option<RtHit> = None;
        let mut stack = [0u32; 64];
        let mut sp = 0usize;
        stack[sp] = 0;
        sp += 1;
        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            let mut t0 = tmin;
            let mut t1 = best_t;
            let mut inside = true;
            for k in 0..3 {
                let a = (node.min[k] - o[k]) * inv[k];
                let b = (node.max[k] - o[k]) * inv[k];
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                if lo > t0 {
                    t0 = lo;
                }
                if hi < t1 {
                    t1 = hi;
                }
                if t0 > t1 {
                    inside = false;
                    break;
                }
            }
            if !inside {
                continue;
            }
            if node.count > 0 {
                let start = node.start as usize;
                let end = start + node.count as usize;
                for i in start..end {
                    let tri = &self.tris[i];
                    let a = tri.p[0];
                    let b = tri.p[1];
                    let c = tri.p[2];
                    let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    let pvec = [
                        d[1] * e2[2] - d[2] * e2[1],
                        d[2] * e2[0] - d[0] * e2[2],
                        d[0] * e2[1] - d[1] * e2[0],
                    ];
                    let det = e1[0] * pvec[0] + e1[1] * pvec[1] + e1[2] * pvec[2];
                    if det.abs() < 1e-9 {
                        continue;
                    }
                    let inv_det = 1.0 / det;
                    let tv = [o[0] - a[0], o[1] - a[1], o[2] - a[2]];
                    let u = (tv[0] * pvec[0] + tv[1] * pvec[1] + tv[2] * pvec[2]) * inv_det;
                    if u < 0.0 || u > 1.0 {
                        continue;
                    }
                    let qvec = [
                        tv[1] * e1[2] - tv[2] * e1[1],
                        tv[2] * e1[0] - tv[0] * e1[2],
                        tv[0] * e1[1] - tv[1] * e1[0],
                    ];
                    let v = (d[0] * qvec[0] + d[1] * qvec[1] + d[2] * qvec[2]) * inv_det;
                    if v < 0.0 || u + v > 1.0 {
                        continue;
                    }
                    let t = (e2[0] * qvec[0] + e2[1] * qvec[1] + e2[2] * qvec[2]) * inv_det;
                    if t > tmin && t < best_t {
                        best_t = t;
                        hit = Some(RtHit {
                            t,
                            tri: i as u32,
                            u,
                            v,
                        });
                    }
                }
            } else if sp + 2 <= stack.len() {
                stack[sp] = node.left;
                stack[sp + 1] = node.right;
                sp += 2;
            }
        }
        hit
    }
}

/// v0.93.0：光追反射——从光栅可见表面沿世界反射向量向 BVH 发 1 次光线（每像素最多 1 条），
/// 命中点用同一套主光阴影 + 材质贴图 + IBL 着色，按 Fresnel × (1−粗糙度)² 混入原像素
/// （`hdr = hdr·(1−w) + 命中色·w`）；未命中保留 IBL 环境反射。粗糙度 > 0.8 不参与（与 SSR 一致），
/// 按行带多线程；纯屏幕空间无关的真实场景求交（能反射屏幕外物体）。
#[allow(clippy::too_many_arguments)]
fn apply_raytrace(
    hdr: &mut [f32],
    depth: &[f32],
    normals: &[f32],
    gloss: &[f32],
    w: u32,
    h: u32,
    strength: f32,
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    bvh: &RtBvh,
    mats: &[MatLite],
    texs: &[&TexImage],
    shadow: Option<&ShadowMap>,
    shadow_strength: f32,
    shadow_softness: f32,
    env: Option<&EnvMap>,
    ibl_strength: f32,
    env_rot: f32,
    env_exp: f32,
) {
    let w = w as usize;
    let h = h as usize;
    let n = w * h;
    if n == 0
        || w < 3
        || h < 3
        || hdr.len() < n * 3
        || depth.len() < n
        || normals.len() < n * 3
        || gloss.len() < n * 2
        || bvh.nodes.is_empty()
    {
        return;
    }
    let s_rt = strength.clamp(0.0, 1.0);
    if s_rt <= 0.001 {
        return;
    }
    let wf = w as f32;
    let hf = h as f32;
    let aspect = (wf / hf).max(0.05);
    let tan = TAN_HALF_FOV;
    // 每像素 4 通道：rgb = 命中色 × 权重，a = 权重（0 = 未命中 / 跳过）。
    let mut refl = vec![[0.0f32; 4]; n];
    let n_threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let bands = n_threads.min(h).max(1);
    let band_rows = (h + bands - 1) / bands;
    {
        let depth_in: &[f32] = depth;
        let normals_in: &[f32] = normals;
        let gloss_in: &[f32] = gloss;
        std::thread::scope(|scope| {
            for (bi, chunk) in refl.chunks_mut(band_rows * w).enumerate() {
                let y0 = bi * band_rows;
                let rows = chunk.len() / w;
                scope.spawn(move || {
                    for row in 0..rows {
                        let y = y0 + row;
                        let v = (y as f32 + 0.5) / hf;
                        let ndcy = (1.0 - 2.0 * v) * tan;
                        for x in 0..w {
                            let i = y * w + x;
                            let d = depth_in[i];
                            if d <= 0.0 {
                                continue;
                            }
                            let gi = i * 2;
                            let ro = gloss_in[gi].clamp(0.0, 1.0);
                            if ro > 0.8 {
                                continue;
                            }
                            let mo = gloss_in[gi + 1].clamp(0.0, 1.0);
                            let no = i * 3;
                            let ns = [normals_in[no], normals_in[no + 1], normals_in[no + 2]];
                            let nl = (ns[0] * ns[0] + ns[1] * ns[1] + ns[2] * ns[2]).sqrt();
                            if !nl.is_finite() || nl < 0.5 {
                                continue;
                            }
                            let nv = [ns[0] / nl, ns[1] / nl, ns[2] / nl];
                            // 视空间法线 → 世界法线（与 raster_band 存的投影互逆）。
                            let mut nw = [
                                right[0] * nv[0] + up[0] * nv[1] + fwd[0] * nv[2],
                                right[1] * nv[0] + up[1] * nv[1] + fwd[1] * nv[2],
                                right[2] * nv[0] + up[2] * nv[1] + fwd[2] * nv[2],
                            ];
                            let z = 1.0 / d;
                            let u = (x as f32 + 0.5) / wf;
                            let ndcx = (u * 2.0 - 1.0) * tan * aspect;
                            let pos = [
                                eye[0] + right[0] * ndcx * z + up[0] * ndcy * z + fwd[0] * z,
                                eye[1] + right[1] * ndcx * z + up[1] * ndcy * z + fwd[1] * z,
                                eye[2] + right[2] * ndcx * z + up[2] * ndcy * z + fwd[2] * z,
                            ];
                            let vx = eye[0] - pos[0];
                            let vy = eye[1] - pos[1];
                            let vz = eye[2] - pos[2];
                            let vl = (vx * vx + vy * vy + vz * vz).sqrt().max(1e-6);
                            let vdir = [vx / vl, vy / vl, vz / vl];
                            let mut ndv = nw[0] * vdir[0] + nw[1] * vdir[1] + nw[2] * vdir[2];
                            if ndv < 0.0 {
                                nw = [-nw[0], -nw[1], -nw[2]];
                                ndv = -ndv;
                            }
                            ndv = ndv.clamp(0.0, 1.0);
                            // 反射向量 R = 2(N·V)N − V。
                            let r = [
                                2.0 * ndv * nw[0] - vdir[0],
                                2.0 * ndv * nw[1] - vdir[1],
                                2.0 * ndv * nw[2] - vdir[2],
                            ];
                            let f0 = 0.04 * (1.0 - mo) + 0.45 * mo;
                            let fres = f0 + (1.0 - f0) * (1.0 - ndv).powi(5);
                            let wgt =
                                s_rt * (1.0 - ro).powi(2) * (0.40 + 0.60 * (fres * 2.2).min(1.0));
                            if wgt < 0.006 {
                                continue;
                            }
                            let eps = (z * 0.002).max(0.5);
                            let o = [
                                pos[0] + nw[0] * eps,
                                pos[1] + nw[1] * eps,
                                pos[2] + nw[2] * eps,
                            ];
                            let Some(hit) = bvh.intersect(o, r, 0.01, 1.0e9) else {
                                continue;
                            };
                            let tri = &bvh.tris[hit.tri as usize];
                            let bu = hit.u;
                            let bv = hit.v;
                            let bw = 1.0 - bu - bv;
                            let hp = [o[0] + r[0] * hit.t, o[1] + r[1] * hit.t, o[2] + r[2] * hit.t];
                            let mut hn = [
                                tri.n[0][0] * bw + tri.n[1][0] * bu + tri.n[2][0] * bv,
                                tri.n[0][1] * bw + tri.n[1][1] * bu + tri.n[2][1] * bv,
                                tri.n[0][2] * bw + tri.n[1][2] * bu + tri.n[2][2] * bv,
                            ];
                            let hl = (hn[0] * hn[0] + hn[1] * hn[1] + hn[2] * hn[2]).sqrt();
                            if hl > 1e-6 {
                                hn = [hn[0] / hl, hn[1] / hl, hn[2] / hl];
                            } else {
                                hn = [-r[0], -r[1], -r[2]];
                            }
                            if hn[0] * r[0] + hn[1] * r[1] + hn[2] * r[2] > 0.0 {
                                hn = [-hn[0], -hn[1], -hn[2]];
                            }
                            let huv = [
                                tri.uv[0][0] * bw + tri.uv[1][0] * bu + tri.uv[2][0] * bv,
                                tri.uv[0][1] * bw + tri.uv[1][1] * bu + tri.uv[2][1] * bv,
                            ];
                            let Some(mat) = mats.get(tri.mat as usize) else {
                                continue;
                            };
                            let tex = mat.tex.map(|i2| texs[i2]);
                            let (col, _) = shade(
                                mat,
                                tex,
                                huv,
                                hn,
                                hp,
                                pos,
                                shadow,
                                shadow_strength,
                                shadow_softness,
                                env,
                                ibl_strength,
                                env_rot,
                                env_exp,
                            );
                            let out = &mut chunk[row * w + x];
                            for k in 0..3 {
                                out[k] = col[k].clamp(0.0, 8.0) * wgt;
                            }
                            out[3] = wgt;
                        }
                    }
                });
            }
        });
    }
    for (i, rr) in refl.iter().enumerate() {
        let wgt = rr[3];
        if wgt > 0.0 {
            for k in 0..3 {
                hdr[i * 3 + k] = hdr[i * 3 + k] * (1.0 - wgt) + rr[k];
            }
        }
    }
}

/// v0.92.0：体积光 / 屏幕空间光轴（1/4 分辨率径向光束，纯函数只改 hdr）。
/// 亮像素掩码 = max(hdr − 1.0, 0) 按 4×4 平均降采样到 1/4；取掩码的亮度加权中心作为光源屏幕位置
/// （自动跟随 HDRI 太阳 / 强高光，不需要知道主光方向），每个低分辨率像素朝它走 24 步累加
/// （每步 ×0.94 衰减，出界即停），再双线性叠回全分辨率 HDR（乘强度 × 4.2）。无亮像素时不生效。
fn apply_godrays(hdr: &mut [f32], w: u32, h: u32, strength: f32) {
    let w = w as usize;
    let h = h as usize;
    let n = w * h;
    if n == 0 || w < 8 || h < 8 || hdr.len() < n * 3 {
        return;
    }
    let s = strength.clamp(0.0, 1.0);
    if s <= 0.001 {
        return;
    }
    let qw = (w + 3) / 4;
    let qh = (h + 3) / 4;
    if qw == 0 || qh == 0 {
        return;
    }
    let mut mask = vec![[0.0f32; 3]; qw * qh];
    let mut total = 0.0f32;
    let mut sum_x = 0.0f32;
    let mut sum_y = 0.0f32;
    for qy in 0..qh {
        for qx in 0..qw {
            let mut acc = [0.0f32; 3];
            let mut cnt = 0.0f32;
            for by in 0..4 {
                let y = qy * 4 + by;
                if y >= h {
                    break;
                }
                for bx in 0..4 {
                    let x = qx * 4 + bx;
                    if x >= w {
                        break;
                    }
                    let o = (y * w + x) * 3;
                    for k in 0..3 {
                        acc[k] += (hdr[o + k] - 1.0).max(0.0);
                    }
                    cnt += 1.0;
                }
            }
            let inv = if cnt > 0.0 { 1.0 / cnt } else { 0.0 };
            let c = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
            mask[qy * qw + qx] = c;
            let l = c[0] + c[1] + c[2];
            total += l;
            sum_x += l * (qx as f32 + 0.5);
            sum_y += l * (qy as f32 + 0.5);
        }
    }
    if total <= 1e-4 {
        return;
    }
    let sqx = sum_x / total;
    let sqy = sum_y / total;
    let steps = 24usize;
    let decay = 0.94f32;
    let inv_steps = 1.0 / steps as f32;
    let mut rays = vec![[0.0f32; 3]; qw * qh];
    for qy in 0..qh {
        for qx in 0..qw {
            let dx = (sqx - (qx as f32 + 0.5)) * inv_steps;
            let dy = (sqy - (qy as f32 + 0.5)) * inv_steps;
            let mut acc = [0.0f32; 3];
            let mut wgt = 1.0f32;
            for i in 1..=steps {
                let px = qx as f32 + 0.49 + dx * i as f32;
                let py = qy as f32 + 0.49 + dy * i as f32;
                let ix = px.floor() as i32;
                let iy = py.floor() as i32;
                if ix < 0 || iy < 0 || ix as usize >= qw || iy as usize >= qh {
                    break;
                }
                let c = mask[iy as usize * qw + ix as usize];
                acc[0] += c[0] * wgt;
                acc[1] += c[1] * wgt;
                acc[2] += c[2] * wgt;
                wgt *= decay;
            }
            rays[qy * qw + qx] = [acc[0] * inv_steps, acc[1] * inv_steps, acc[2] * inv_steps];
        }
    }
    let gain = s * 4.2;
    for y in 0..h {
        for x in 0..w {
            let fx = (x as f32 + 0.5) / 4.0 - 0.5;
            let fy = (y as f32 + 0.5) / 4.0 - 0.5;
            let x0 = fx.floor() as i32;
            let y0 = fy.floor() as i32;
            let tx = fx - x0 as f32;
            let ty = fy - y0 as f32;
            let g = |ix: i32, iy: i32| -> [f32; 3] {
                if ix < 0 || iy < 0 || ix >= qw as i32 || iy >= qh as i32 {
                    [0.0; 3]
                } else {
                    rays[iy as usize * qw + ix as usize]
                }
            };
            let c00 = g(x0, y0);
            let c10 = g(x0 + 1, y0);
            let c01 = g(x0, y0 + 1);
            let c11 = g(x0 + 1, y0 + 1);
            let o = (y * w + x) * 3;
            for k in 0..3 {
                let top = c00[k] + (c10[k] - c00[k]) * tx;
                let bot = c01[k] + (c11[k] - c01[k]) * tx;
                hdr[o + k] += (top + (bot - top) * ty) * gain;
            }
        }
    }
}

// ─────────────────────────── 渲染器 ───────────────────────────

#[derive(Clone, PartialEq, Eq)]
struct RenderKey {
    w: u32,
    h: u32,
    cam: [u32; 6],
    sig: u64,
    /// v0.94.0：渲染设置指纹（追加天气预设 / 强度 / 风 / 气温 / 积雪 / 动画 / 30 fps 时间相位）。
    settings: [u32; 38],
}

#[derive(Clone)]
struct MatLite {
    base: [f32; 3],
    metallic: f32,
    roughness: f32,
    emissive: [f32; 3],
    emissive_strength: f32,
    /// 索引到本次渲染的贴图表（None = 纯色）。
    tex: Option<usize>,
}

#[derive(Clone, Copy)]
struct RTri {
    p: [[f32; 3]; 3],
    n: [[f32; 3]; 3],
    uv: [[f32; 2]; 3],
    mat: u32,
}

#[derive(Clone, Copy)]
struct SVert {
    sx: f32,
    sy: f32,
    invz: f32,
    /// 透视校正用：属性 / depth（uv2 + n3 + pos3 = 8 个）。
    a: [f32; 8],
}

#[derive(Clone, Copy)]
struct CVert {
    cx: f32,
    cy: f32,
    cz: f32,
    p: [f32; 3],
    n: [f32; 3],
    uv: [f32; 2],
}

#[derive(Clone, Copy)]
struct PTri {
    a: SVert,
    b: SVert,
    c: SVert,
    /// 已乘 invz 的材质索引（0 号材质永远存在）。
    mat: u32,
    bbox: [i32; 4],
}

/// v0.91.0：阴影图缓存键——世界三角形顶点坐标 + 三角形数的 FNV-1a（阴影图只依赖这些和固定主光）。
fn shadow_cache_key(tris: &[RTri]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: f32| {
        for b in v.to_bits().to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for t in tris {
        for p in t.p {
            for v in p {
                mix(v);
            }
        }
    }
    h ^= tris.len() as u64;
    h.wrapping_mul(0x0000_0100_0000_01b3)
}

/// 主光方向阴影图（v0.81.0）：沿 KEY_DIR 正交投影整个场景，1024² 深度缓冲，
/// 采样时按法线斜率加 bias 并做 3×3 PCF。纯 CPU，无需 GPU 纹理。
struct ShadowMap {
    res: usize,
    r: [f32; 3],
    u: [f32; 3],
    ld: [f32; 3],
    cx: f32,
    cy: f32,
    half: f32,
    /// 每 texel 存 dot(世界坐标, ld)：越大离光源越近（遮挡者）；NEG_INFINITY = 无几何。
    depth: Vec<f32>,
}

impl ShadowMap {
    fn build(tris: &[RTri]) -> Option<Self> {
        if tris.is_empty() {
            return None;
        }
        let norm = |v: [f32; 3]| -> [f32; 3] {
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-9);
            [v[0] / l, v[1] / l, v[2] / l]
        };
        let cross = |a: [f32; 3], b: [f32; 3]| -> [f32; 3] {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let ld = norm(KEY_DIR);
        let up_ref = if ld[1].abs() > 0.95 {
            [0.0, 0.0, 1.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let r = norm(cross(up_ref, ld));
        let u = norm(cross(ld, r));
        let mut min_r = f32::INFINITY;
        let mut max_r = f32::NEG_INFINITY;
        let mut min_u = f32::INFINITY;
        let mut max_u = f32::NEG_INFINITY;
        for t in tris {
            for p in t.p {
                let pr = p[0] * r[0] + p[1] * r[1] + p[2] * r[2];
                let pu = p[0] * u[0] + p[1] * u[1] + p[2] * u[2];
                min_r = min_r.min(pr);
                max_r = max_r.max(pr);
                min_u = min_u.min(pu);
                max_u = max_u.max(pu);
            }
        }
        if !min_r.is_finite() || !min_u.is_finite() {
            return None;
        }
        let cx = (min_r + max_r) * 0.5;
        let cy = (min_u + max_u) * 0.5;
        let half = (((max_r - min_r).max(max_u - min_u)) * 0.5 * 1.06).max(1.0);
        let res = 1024usize;
        let rf = res as f32;
        let inv_half = 0.5 / half;
        let mut depth = vec![f32::NEG_INFINITY; res * res];
        // 正交投影：x/y 直接线性映射到纹理像素，深度 = dot(p, ld)。
        let proj = |p: [f32; 3]| -> [f32; 3] {
            let pr = p[0] * r[0] + p[1] * r[1] + p[2] * r[2];
            let pu = p[0] * u[0] + p[1] * u[1] + p[2] * u[2];
            let pl = p[0] * ld[0] + p[1] * ld[1] + p[2] * ld[2];
            [
                ((pr - cx) * inv_half + 0.5) * rf,
                (0.5 - (pu - cy) * inv_half) * rf,
                pl,
            ]
        };
        for t in tris {
            let a = proj(t.p[0]);
            let b = proj(t.p[1]);
            let c = proj(t.p[2]);
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.abs() < 1e-4 {
                continue;
            }
            let inv_area = 1.0 / area;
            let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i32;
            let x1 = a[0].max(b[0]).max(c[0]).ceil().min(rf) as i32;
            let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i32;
            let y1 = a[1].max(b[1]).max(c[1]).ceil().min(rf) as i32;
            for py in y0..y1 {
                let fy = py as f32 + 0.5;
                for px in x0..x1 {
                    let fx = px as f32 + 0.5;
                    let w0 = ((b[0] - fx) * (c[1] - fy) - (b[1] - fy) * (c[0] - fx)) * inv_area;
                    let w1 = ((c[0] - fx) * (a[1] - fy) - (c[1] - fy) * (a[0] - fx)) * inv_area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let d = w0 * a[2] + w1 * b[2] + w2 * c[2];
                    let idx = py as usize * res + px as usize;
                    if d > depth[idx] {
                        depth[idx] = d;
                    }
                }
            }
        }
        Some(Self {
            res,
            r,
            u,
            ld,
            cx,
            cy,
            half,
            depth,
        })
    }

    /// 0 = 完全被挡、1 = 完全受光。`n` 是像素法线（斜率 bias）。
    /// `softness <= 0` 走 v0.81 的 3×3 PCF；`> 0` 走 PCSS：16 样本遮挡搜索 + 自适应半径 PCF。
    /// 遮挡物离受光点越近 penumbra 越小（接触处锐），越远越大（远处柔）。
    fn sample(&self, pos: [f32; 3], n: [f32; 3], softness: f32) -> f32 {
        let pr = pos[0] * self.r[0] + pos[1] * self.r[1] + pos[2] * self.r[2];
        let pu = pos[0] * self.u[0] + pos[1] * self.u[1] + pos[2] * self.u[2];
        let pl = pos[0] * self.ld[0] + pos[1] * self.ld[1] + pos[2] * self.ld[2];
        let rf = self.res as f32;
        let sx = ((pr - self.cx) / (2.0 * self.half) + 0.5) * rf;
        let sy = (0.5 - (pu - self.cy) / (2.0 * self.half)) * rf;
        if sx < 0.0 || sy < 0.0 || sx >= rf || sy >= rf {
            return 1.0;
        }
        let ndl = (n[0] * self.ld[0] + n[1] * self.ld[1] + n[2] * self.ld[2]).max(0.0);
        let slope = ((1.0 - ndl * ndl).max(0.0)).sqrt() / ndl.max(0.12);
        let texel = 2.0 * self.half / rf;
        let bias = texel * (1.25 + 1.8 * slope.min(4.0)) + self.half * 0.0004;
        let px = sx.floor() as i32;
        let py = sy.floor() as i32;
        let soft = softness.clamp(0.0, 1.0);
        if soft <= 0.001 {
            // v0.81：固定 3×3 PCF（柔和度 0 时保留原行为）。
            let mut lit = 0.0f32;
            let mut cnt = 0.0f32;
            for dy in -1..=1 {
                let iy = (py + dy).clamp(0, self.res as i32 - 1) as usize;
                for dx in -1..=1 {
                    let ix = (px + dx).clamp(0, self.res as i32 - 1) as usize;
                    let occ = self.depth[iy * self.res + ix];
                    if occ <= pl + bias {
                        lit += 1.0;
                    }
                    cnt += 1.0;
                }
            }
            return lit / cnt;
        }
        // 16 个 Vogel 盘采样点（半径 0..1），遮挡搜索与 PCF 复用。
        const TAPS: [[f32; 2]; 16] = [
            [0.1768, 0.0000], [-0.2258, 0.2068], [0.0346, -0.3938], [0.2846, 0.3712],
            [-0.5222, -0.0924], [0.4947, -0.3147], [-0.1655, 0.6155], [-0.3156, -0.6076],
            [0.6846, 0.2500], [-0.7123, 0.2940], [0.3434, -0.7337], [0.2537, 0.8089],
            [-0.7647, -0.4432], [0.8971, -0.1972], [-0.5475, 0.7788], [-0.1265, -0.9761],
        ];
        let cx = px as f32 + 0.5;
        let cy = py as f32 + 0.5;
        // 1) 遮挡搜索：在接收点周围 search_r texel 内找比它更靠近光源的遮挡物，求平均遮挡深度。
        let search_r = 3.0 + 4.0 * soft;
        let mut sum = 0.0f32;
        let mut cnt = 0.0f32;
        for t in TAPS.iter() {
            let ix = (cx + t[0] * search_r) as i32;
            let iy = (cy + t[1] * search_r) as i32;
            if ix < 0 || iy < 0 || ix >= self.res as i32 || iy >= self.res as i32 {
                continue;
            }
            let occ = self.depth[iy as usize * self.res + ix as usize];
            if occ.is_finite() && occ > pl + bias {
                sum += occ;
                cnt += 1.0;
            }
        }
        if cnt <= 0.0 {
            return 1.0; // 附近没有遮挡物 → 全亮
        }
        let avg = sum / cnt;
        let dist = (avg - pl).max(0.0);
        if dist <= 1e-3 {
            return 1.0;
        }
        // 2) penumbra 宽度：光源角半径（随柔和度 0.02..0.14 rad）× 遮挡距离 / texel 世界尺寸。
        let ang = 0.02 + 0.12 * soft;
        let pen_tex = dist * ang / texel;
        let fr = pen_tex.clamp(0.75, 10.0);
        let mut lit = 1.0f32; // 中心样本权重 1
        let mut total = 1.0f32;
        for t in TAPS.iter() {
            let ix = (cx + t[0] * fr).clamp(0.0, rf - 1.0) as i32;
            let iy = (cy + t[1] * fr).clamp(0.0, rf - 1.0) as i32;
            let occ = self.depth[iy as usize * self.res + ix as usize];
            if occ <= pl + bias {
                lit += 1.0;
            }
            total += 1.0;
        }
        lit / total
    }
}

/// 大气雾（v0.87.0）：距离雾 + 指数高度衰减 + 太阳前向散射，只作用于几何像素（`depth > 0`，天空保持原样）。
/// - 雾色：HDRI 启用时取同一方位、地平线上方一点（0.14 ≈ 8°）的 HDRI 辐射 × 亮度（16×9 低分辨率网格
///   双线性插值，省采样），否则取背景地平线色（暮色 / 夜空）；再叠加沿主光方向的前向散射高光（8 次幂）。
/// - 消光：σ = fog_density × 0.018 /m；`τ = σ × [(1−falloff)·T + falloff·∫exp(−y/H)dt]`，H = 5 m，
///   y 取世界高度（mm→m，地平面 y = 0）。雾量 `f = 1 − exp(−τ)`（夹 ≤ 0.95），
///   `hdr = hdr·(1−f) + fog_col·f`。
/// 全分辨率、按行带多线程（每像素独立）。
#[allow(clippy::too_many_arguments)]
fn apply_atmosphere_fog(
    hdr: &mut [f32],
    depth: &[f32],
    w: u32,
    h: u32,
    rs: &RenderSettings,
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    env: Option<&EnvMap>,
) {
    let wu = w as usize;
    let hu = h as usize;
    let density = rs.fog_density.clamp(0.0, 2.0);
    if density <= 1e-4 || wu == 0 || hu == 0 {
        return;
    }
    let falloff = rs.fog_falloff.clamp(0.0, 1.0);
    let sun_k = rs.fog_sun.clamp(0.0, 1.0);
    let wf = w as f32;
    let hf = h as f32;
    let aspect = (wf / hf).max(0.05);
    // 1) 低分辨率雾色网格（16×9）：HDRI 地平线辐射 / 背景地平线色。
    const GW: usize = 16;
    const GH: usize = 9;
    let mut grid = [[0.0f32; 3]; GW * GH];
    for gy in 0..GH {
        let v = (gy as f32 + 0.5) / GH as f32;
        let ndcy = (1.0 - 2.0 * v) * TAN_HALF_FOV;
        for gx in 0..GW {
            let u = (gx as f32 + 0.5) / GW as f32;
            let ndcx = (2.0 * u - 1.0) * TAN_HALF_FOV * aspect;
            let mut d = [
                fwd[0] + right[0] * ndcx + up[0] * ndcy,
                fwd[1] + right[1] * ndcx + up[1] * ndcy,
                fwd[2] + right[2] * ndcx + up[2] * ndcy,
            ];
            let dl = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
            d = [d[0] / dl, d[1] / dl, d[2] / dl];
            let hd = [d[0], 0.14, d[2]];
            let hl = (hd[0] * hd[0] + hd[1] * hd[1] + hd[2] * hd[2]).sqrt().max(1e-6);
            let hor = [hd[0] / hl, hd[1] / hl, hd[2] / hl];
            let c = if let Some(env) = env {
                let s = env.sample_dir(env_rotate_dir(hor, rs.hdri_rot));
                let ex = rs.hdri_exposure;
                [s[0] * ex, s[1] * ex, s[2] * ex]
            } else {
                let bg = if rs.bg == 2 { 2 } else { 1 };
                bg_color(bg, 0.62)
            };
            grid[gy * GW + gx] = [
                c[0].clamp(0.0, 16.0),
                c[1].clamp(0.0, 16.0),
                c[2].clamp(0.0, 16.0),
            ];
        }
    }
    let eye_y_m = eye[1] / 1000.0;
    // 高度雾特征高度 H = 5 m（场景地面在 y = 0）。
    const H_M: f32 = 5.0;
    let sigma = density * 0.018;
    let ld = {
        let l = (KEY_DIR[0] * KEY_DIR[0] + KEY_DIR[1] * KEY_DIR[1] + KEY_DIR[2] * KEY_DIR[2])
            .sqrt()
            .max(1e-6);
        [KEY_DIR[0] / l, KEY_DIR[1] / l, KEY_DIR[2] / l]
    };
    let bands = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let bands = bands.min(hu).max(1);
    let band_rows = (hu + bands - 1) / bands;
    std::thread::scope(|scope| {
        for (bi, (cb, db)) in hdr
            .chunks_mut(band_rows * wu * 3)
            .zip(depth.chunks(band_rows * wu))
            .enumerate()
        {
            let y0 = bi * band_rows;
            let rows = (cb.len() / (wu * 3)).min(db.len() / wu);
            scope.spawn(move || {
                for r in 0..rows {
                    let y = y0 + r;
                    let ndcy = (1.0 - 2.0 * (y as f32 + 0.5) / hf) * TAN_HALF_FOV;
                    let gy = ((y as f32 + 0.5) / hf * GH as f32 - 0.5).clamp(0.0, GH as f32 - 1.0);
                    let gy0 = gy.floor() as usize;
                    let gy1 = (gy0 + 1).min(GH - 1);
                    let ty = gy - gy0 as f32;
                    for x in 0..wu {
                        let di = r * wu + x;
                        let d = db[di];
                        if d <= 0.0 {
                            continue;
                        }
                        let z_mm = 1.0 / d;
                        let ndcx = (2.0 * (x as f32 + 0.5) / wf - 1.0) * TAN_HALF_FOV * aspect;
                        let mut ray = [
                            fwd[0] + right[0] * ndcx + up[0] * ndcy,
                            fwd[1] + right[1] * ndcx + up[1] * ndcy,
                            fwd[2] + right[2] * ndcx + up[2] * ndcy,
                        ];
                        let rl = (ray[0] * ray[0] + ray[1] * ray[1] + ray[2] * ray[2])
                            .sqrt()
                            .max(1e-6);
                        ray = [ray[0] / rl, ray[1] / rl, ray[2] / rl];
                        let cf = (ray[0] * fwd[0] + ray[1] * fwd[1] + ray[2] * fwd[2]).max(0.05);
                        let t_m = z_mm / cf / 1000.0;
                        // 沿视线的指数高度雾光学厚度积分：∫ exp(-(eye_y + ray_y·t)/H) dt。
                        let k = ray[1] / H_M;
                        let base = (-eye_y_m / H_M).exp();
                        let i_h = if k.abs() > 1e-4 {
                            base * (1.0 - (-k * t_m).exp()) / k
                        } else {
                            base * t_m
                        };
                        let eff = t_m * (1.0 - falloff) + i_h.clamp(0.0, t_m) * falloff;
                        let tau = sigma * eff;
                        let f = (1.0 - (-tau).exp()).clamp(0.0, 0.95);
                        if f < 1e-4 {
                            continue;
                        }
                        let gx = ((x as f32 + 0.5) / wf * GW as f32 - 0.5).clamp(0.0, GW as f32 - 1.0);
                        let gx0 = gx.floor() as usize;
                        let gx1 = (gx0 + 1).min(GW - 1);
                        let tx = gx - gx0 as f32;
                        let p00 = grid[gy0 * GW + gx0];
                        let p10 = grid[gy0 * GW + gx1];
                        let p01 = grid[gy1 * GW + gx0];
                        let p11 = grid[gy1 * GW + gx1];
                        let s = (ray[0] * ld[0] + ray[1] * ld[1] + ray[2] * ld[2]).max(0.0);
                        let s2 = s * s;
                        let s4 = s2 * s2;
                        let glow = s4 * s4 * sun_k * 0.85;
                        let o = (r * wu + x) * 3;
                        for ch in 0..3 {
                            let top = p00[ch] + (p10[ch] - p00[ch]) * tx;
                            let bot = p01[ch] + (p11[ch] - p01[ch]) * tx;
                            let fc = (top + (bot - top) * ty) + KEY_COL[ch] * glow;
                            cb[o + ch] = cb[o + ch] * (1.0 - f) + fc * f;
                        }
                    }
                }
            });
        }
    });
}

pub struct SceneRenderer {
    assets_dir: Option<PathBuf>,
    materials: HashMap<u32, Material>,
    textures: HashMap<u32, TexImage>,
    meshes: HashMap<u32, MeshData>,
    tex: Option<TextureHandle>,
    tex_size: [usize; 2],
    cached_key: Option<RenderKey>,
    serial: u32,
    pub last_ms: f32,
    pub last_tris: u32,
    pub last_size: [u32; 2],
    /// v0.80.0：后处理设置（曝光 / 色调映射 / 泛光 / 暗角 / 背景），随 ui.toml 落盘。
    pub settings: RenderSettings,
    /// v0.85.0：HDRI 环境贴图（由 `settings.hdri` 同步加载；None = 程序化天空）。
    env_map: Option<EnvMap>,
    /// 最近一次尝试加载的 `settings.hdri`（避免每帧重读磁盘）。
    env_loaded_path: String,
    /// HDRI 加载状态（右栏「渲染」页显示）。
    pub hdri_status: String,
    /// v0.88.0：反射探针捕获的 64×32 等距柱状环境（None = 未捕获 / 未启用）。
    probe_map: Option<EnvMap>,
    /// 捕获时的输入指纹（场景签名 + 探针位置 + HDRI 参数 + ibl / bg）；一致才复用。
    probe_key: Option<[u32; 11]>,
    /// 反射探针状态（右栏「渲染」页显示）。
    pub probe_status: String,
    /// v0.90.0：上次渲染各阶段耗时（ms）：[光栅, 阴影图, SSAO, SSR, 大气雾, 后处理, 体积光, 光追, 天气]；
    /// `render_pixels_view` 拿的是 `&self`，所以用 `Cell` 写回；未启用 / 跳过的阶段记 0。
    pub pass_ms: std::cell::Cell<[f32; 9]>,
    /// v0.91.0：阴影图缓存（键 = 世界三角形顶点指纹；命中时阴影图阶段≈0 ms）。
    shadow_cache: std::cell::RefCell<Option<(u64, ShadowMap)>>,
    /// v0.93.0：光追 BVH 缓存（同指纹键；关光追时清空）。
    rt_cache: std::cell::RefCell<Option<(u64, RtBvh)>>,
    /// v0.94.0：天气动画时钟（非晴 + 动画开时按 30 fps 重渲粒子 / 阵风 / 云层）。
    weather_epoch: Instant,
    /// v0.95.0：天气动画期间的动态分辨率倍率（1.0 = 按 render_scale 全量渲染；
    /// 帧耗时超 37 ms 时按像素预算自动收敛，保 30 fps 动画不卡 UI）。
    weather_anim_scale: f32,
}

impl SceneRenderer {
    pub fn new(assets_dir: Option<&Path>) -> Self {
        let mut me = Self {
            assets_dir: assets_dir.map(|p| p.to_path_buf()),
            materials: HashMap::new(),
            textures: HashMap::new(),
            meshes: HashMap::new(),
            tex: None,
            tex_size: [0, 0],
            cached_key: None,
            serial: 0,
            last_ms: 0.0,
            last_tris: 0,
            last_size: [0, 0],
            settings: RenderSettings::default(),
            env_map: None,
            env_loaded_path: String::new(),
            hdri_status: "未加载 HDRI（程序化天空）".to_owned(),
            probe_map: None,
            probe_key: None,
            probe_status: "未启用反射探针（用 HDRI / 程序化环境）".to_owned(),
            pass_ms: std::cell::Cell::new([0.0; 9]),
            shadow_cache: std::cell::RefCell::new(None),
            rt_cache: std::cell::RefCell::new(None),
            weather_epoch: Instant::now(),
            weather_anim_scale: 1.0,
        };
        me.load_assets();
        me
    }

    fn load_assets(&mut self) {
        let Some(dir) = self.assets_dir.clone() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(dir.join("assets.json")) else {
            return;
        };
        let Ok(parsed) = serde_json::from_str::<AssetsJson>(&text) else {
            return;
        };
        for t in &parsed.textures {
            if let Some(img) = TexImage::from_png(&dir.join(&t.path)) {
                self.textures.insert(t.id, img);
            }
        }
        for m in &parsed.models {
            if let Some(mesh) = load_glb_mesh(&dir.join(&m.path)) {
                self.meshes.insert(m.id, mesh);
            }
        }
        for d in &parsed.materials {
            self.materials.insert(d.asset, Material::from_def(d));
        }
    }

    #[allow(dead_code)]
    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    #[allow(dead_code)]
    pub fn texture_count(&self) -> usize {
        self.textures.len()
    }

    #[allow(dead_code)]
    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// HDRI 路径解析：绝对路径直接用；相对路径落在 assets 目录（如 `hdri/golden_hour.hdr`）。
    pub fn resolve_hdri_path(&self, p: &str) -> PathBuf {
        let path = Path::new(p);
        if path.is_absolute() {
            path.to_path_buf()
        } else if let Some(dir) = &self.assets_dir {
            dir.join(path)
        } else {
            path.to_path_buf()
        }
    }

    /// v0.85.0：加载 HDRI（空串 = 清除回程序化天空）。失败时清空环境并保留状态文案；
    /// 不会自动重试，改路径 / 重新拖入 / 清空后再填即可重载。
    pub fn load_hdri(&mut self, path: &str) -> Result<String, String> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            self.env_map = None;
            self.env_loaded_path.clear();
            self.hdri_status = "未加载 HDRI（程序化天空）".to_owned();
            return Ok(self.hdri_status.clone());
        }
        let full = self.resolve_hdri_path(trimmed);
        match EnvMap::load(&full) {
            Ok(env) => {
                let (w, h) = env.dims();
                let msg = format!("已加载 HDRI {}×{} · 峰值亮度 {:.1}", w, h, env.peak);
                self.env_map = Some(env);
                self.env_loaded_path = trimmed.to_owned();
                self.hdri_status = msg.clone();
                Ok(msg)
            }
            Err(e) => {
                self.env_map = None;
                self.env_loaded_path = trimmed.to_owned();
                let msg = format!("HDRI 加载失败：{e}");
                self.hdri_status = msg.clone();
                Err(msg)
            }
        }
    }

    /// 每帧渲染前同步：`settings.hdri` 变了就加载 / 清除环境贴图。
    fn sync_env(&mut self) {
        let want = self.settings.hdri.trim().to_owned();
        if want != self.env_loaded_path {
            let _ = self.load_hdri(&want);
        }
    }

    /// v0.88.0：探针缓存键（场景签名 + 探针位置 + HDRI 路径 / 旋转 / 亮度 + IBL 开关与强度 + 背景）。
    fn probe_key_of(scene: &Scene, rs: &RenderSettings) -> [u32; 11] {
        let sig = scene_sig(scene);
        let norm = |v: f32| if v == 0.0 { 0.0f32.to_bits() } else { v.to_bits() };
        let mut h: u32 = 2166136261;
        for b in rs.hdri.trim().as_bytes() {
            h ^= *b as u32;
            h = h.wrapping_mul(16777619);
        }
        [
            sig as u32,
            (sig >> 32) as u32,
            norm(rs.probe_x),
            norm(rs.probe_y),
            norm(rs.probe_z),
            h,
            norm(rs.hdri_rot),
            norm(rs.hdri_exposure),
            rs.ibl as u32,
            norm(rs.ibl_strength),
            rs.bg as u32,
        ]
    }

    /// v0.88.0：按需捕获反射探针（开启且输入指纹变化时重捕获）；关闭时清空缓存。
    /// 画面每帧 `paint` 开头调用；测试 / 外部工具可直接调它后再 `render_pixels`。
    pub fn sync_probe(&mut self, scene: &Scene) {
        if !self.settings.probe {
            self.probe_map = None;
            self.probe_key = None;
            self.probe_status = "未启用反射探针（用 HDRI / 程序化环境）".to_owned();
            return;
        }
        let rs = self.settings.clone().sanitized();
        let key = Self::probe_key_of(scene, &rs);
        if self.probe_key == Some(key) && self.probe_map.is_some() {
            return;
        }
        let t0 = Instant::now();
        let pos = [rs.probe_x, rs.probe_y, rs.probe_z];
        match self.capture_probe(scene, pos) {
            Some(env) => {
                let (pw, ph) = env.dims();
                let ms = t0.elapsed().as_secs_f32() * 1000.0;
                self.probe_status = format!("已捕获 {pw}×{ph} · 6 面 48² · {ms:.1} ms");
                self.probe_map = Some(env);
                self.probe_key = Some(key);
            }
            None => {
                self.probe_map = None;
                self.probe_key = None;
                self.probe_status = "反射探针捕获失败".to_owned();
            }
        }
    }

    /// v0.88.0：从 `pos` 朝 ±X / ±Y / ±Z 六面各渲一张 48×48（半视场 tan = 1，即 90° 立方体面）简版视图
    /// （关阴影 / SSAO / SSR / 雾 / 泛光 / 暗角 / 色调映射，背景用不透明暮色渐变），按世界方向重投影成
    /// 64×32 等距柱状线性环境（sRGB → 线性 × 2.5），建预滤波 mip 链与辐照度图。
    fn capture_probe(&self, scene: &Scene, pos: [f32; 3]) -> Option<EnvMap> {
        const S: u32 = 48;
        const PW: usize = 64;
        const PH: usize = 32;
        let mut prs = self.settings.clone().sanitized();
        prs.probe = false;
        prs.shadows = false;
        prs.ssao = false;
        prs.ssr = false;
        prs.raytrace = false;
        prs.rt_strength = 0.0;
        // 反射探针不捕天气（云层 / 粒子 / 积雪会污染环境反射）。
        prs.weather = 0;
        prs.weather_intensity = 1.0;
        prs.weather_wind = 0.0;
        prs.weather_temp_c = 18.0;
        prs.weather_snow_cover = 0.0;
        prs.weather_anim = false;
        prs.weather_time = 0.0;
        prs.fog = false;
        prs.bloom = 0.0;
        prs.vignette = 0.0;
        prs.tonemap = false;
        prs.exposure = 1.0;
        prs.bg = 1;
        // 六面：(fwd, up)；right = up × fwd，up' = fwd × right（与主相机 right/up/fwd 同手性）。
        let faces: [([f32; 3], [f32; 3]); 6] = [
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
            ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
            ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
        ];
        let cross = |a: [f32; 3], b: [f32; 3]| -> [f32; 3] {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let mut bases: Vec<([f32; 3], [f32; 3], [f32; 3])> = Vec::with_capacity(6);
        let mut imgs: Vec<Vec<u8>> = Vec::with_capacity(6);
        for (fwd, up0) in faces {
            let right = cross(up0, fwd);
            let up = cross(fwd, right);
            let (rgba, _) =
                self.render_pixels_view(scene, None, pos, right, up, fwd, 1.0, &prs, S, S);
            bases.push((right, up, fwd));
            imgs.push(rgba);
        }
        // sRGB8 → 线性 ×2.5 查表（LDR 捕获，给高光反射留余量）。
        let mut lut = [0.0f32; 256];
        for (i, v) in lut.iter_mut().enumerate() {
            *v = ((i as f32) / 255.0).powf(2.2) * 2.5;
        }
        let sf = S as f32;
        let su = S as usize;
        let mut px = vec![[0.0f32; 3]; PW * PH];
        for py in 0..PH {
            let v = (py as f32 + 0.5) / PH as f32;
            for x in 0..PW {
                let u = (x as f32 + 0.5) / PW as f32;
                let d = env_uv_to_dir(u, v);
                // 取与方向点积最大的面（立方体主导轴），再反投影到该面像素并双线性取样。
                let mut fi = 0usize;
                let mut best = f32::NEG_INFINITY;
                for (i, (_, _, f)) in bases.iter().enumerate() {
                    let df = d[0] * f[0] + d[1] * f[1] + d[2] * f[2];
                    if df > best {
                        best = df;
                        fi = i;
                    }
                }
                let (r, uu, f) = bases[fi];
                let df = (d[0] * f[0] + d[1] * f[1] + d[2] * f[2]).max(1e-6);
                let dr = (d[0] * r[0] + d[1] * r[1] + d[2] * r[2]) / df;
                let du = (d[0] * uu[0] + d[1] * uu[1] + d[2] * uu[2]) / df;
                let fx = ((dr * 0.5 + 0.5) * sf - 0.5).clamp(0.0, sf - 1.0);
                let fy = ((0.5 - du * 0.5) * sf - 0.5).clamp(0.0, sf - 1.0);
                let x0 = fx.floor() as usize;
                let y0 = fy.floor() as usize;
                let x1 = (x0 + 1).min(su - 1);
                let y1 = (y0 + 1).min(su - 1);
                let tx = fx - x0 as f32;
                let ty = fy - y0 as f32;
                let img = &imgs[fi];
                let mut c = [0.0f32; 3];
                for ch in 0..3 {
                    let p00 = img[(y0 * su + x0) * 4 + ch];
                    let p10 = img[(y0 * su + x1) * 4 + ch];
                    let p01 = img[(y1 * su + x0) * 4 + ch];
                    let p11 = img[(y1 * su + x1) * 4 + ch];
                    let top = p00 as f32 + (p10 as f32 - p00 as f32) * tx;
                    let bot = p01 as f32 + (p11 as f32 - p01 as f32) * tx;
                    let b = (top + (bot - top) * ty).clamp(0.0, 255.0).round() as usize;
                    c[ch] = lut[b].clamp(0.0, 16.0);
                }
                px[py * PW + x] = c;
            }
        }
        Some(EnvMap::from_rgb(PW, PH, px))
    }

    /// 画到 `rect`：相机/场景/尺寸没变就复用上次的纹理，变了才重渲上传。
    pub fn paint(
        &mut self,
        ctx: &egui::Context,
        rect: Rect,
        scene: &Scene,
        cam: &OrbitCam,
    ) -> Option<egui::TextureId> {
        if rect.width() < 32.0 || rect.height() < 32.0 {
            return None;
        }
        self.sync_env();
        self.sync_probe(scene);
        // v0.94.0：天气动画——非晴且开动画时按 30 fps 推进时间相位并请求下一帧重绘；
        // 晴 / 关动画时时间固定为 0，渲染缓存保持命中（不产生后台重绘）。
        if self.settings.weather != 0 && self.settings.weather_anim {
            let t = self.weather_epoch.elapsed().as_secs_f32();
            self.settings.weather_time = (t * 30.0).floor() / 30.0;
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        } else {
            self.settings.weather_time = 0.0;
            self.weather_anim_scale = 1.0;
        }
        let ppp = ctx.pixels_per_point().max(0.5);
        let want_w = (rect.width() * ppp).round().clamp(200.0, 1120.0) as u32;
        let scale = want_w as f32 / (rect.width() * ppp).max(1.0);
        let want_h = ((rect.height() * ppp * scale).round() as u32).clamp(120, 900);
        let key = RenderKey {
            w: want_w,
            h: want_h,
            cam: cam_key(cam),
            sig: scene_sig(scene),
            settings: self.settings.key(),
        };
        if self.cached_key.as_ref() != Some(&key) {
            let before_scale = self.weather_anim_scale;
            self.render_cache(ctx, scene, cam, want_w, want_h);
            // v0.95.0：动态分辨率变化时下一帧按新尺寸重渲（即使天气时间相位没跨格）。
            self.cached_key = if (self.weather_anim_scale - before_scale).abs() > 0.004 {
                None
            } else {
                Some(key)
            };
        }
        self.tex.as_ref().map(|t| t.id())
    }

    fn render_cache(&mut self, ctx: &egui::Context, scene: &Scene, cam: &OrbitCam, w: u32, h: u32) {
        let t0 = Instant::now();
        // v0.89.0：渲染缩放——内部按 rw×rh 渲染，再由线性纹理采样放大到显示尺寸（HUD 显示实际内部分辨率）。
        let mut scale = self.settings.clone().sanitized().render_scale;
        let anim_on = self.settings.weather != 0 && self.settings.weather_anim;
        if anim_on {
            // v0.95.0：天气动画动态分辨率——在用户 render_scale 基础上乘动画倍率；
            // 最低 0.30×（防极小窗口），只有动画开且帧超预算时才会收敛。
            scale = (scale * self.weather_anim_scale).clamp(0.30, 1.0);
        }
        let rw = (((w as f32) * scale).round() as u32).max(160).min(w);
        let rh = (((h as f32) * scale).round() as u32).max(100).min(h);
        let (rgba, tris) = self.render_pixels(scene, cam, rw, rh);
        let img = ColorImage::from_rgba_unmultiplied([rw as usize, rh as usize], &rgba);
        let size = [rw as usize, rh as usize];
        if let Some(handle) = &mut self.tex {
            if self.tex_size == size {
                handle.set(img, TextureOptions::LINEAR);
            } else {
                self.serial = self.serial.wrapping_add(1);
                self.tex = Some(ctx.load_texture(
                    format!("scene-render-{}", self.serial),
                    img,
                    TextureOptions::LINEAR,
                ));
                self.tex_size = size;
            }
        } else {
            self.serial = self.serial.wrapping_add(1);
            self.tex = Some(ctx.load_texture(
                format!("scene-render-{}", self.serial),
                img,
                TextureOptions::LINEAR,
            ));
            self.tex_size = size;
        }
        self.last_ms = t0.elapsed().as_secs_f32() * 1000.0;
        self.last_tris = tris;
        self.last_size = [rw, rh];
        // v0.95.0：按实测帧耗时调节天气动画倍率（目标 30 fps ≈ 33 ms，28–37 ms 死区；单帧变化限幅）。
        // 倍率变化由 paint() 检测并让缓存键失效，下一帧按新尺寸重渲。
        if anim_on {
            self.weather_anim_scale = weather_anim_scale_step(self.weather_anim_scale, self.last_ms);
        }
    }

    /// 渲染一帧，返回 RGBA8（直通 alpha：背景 0，几何 255）与三角形数。
    pub fn render_pixels(&self, scene: &Scene, cam: &OrbitCam, w: u32, h: u32) -> (Vec<u8>, u32) {
        self.render_pixels_subset(scene, None, cam, w, h)
    }

    /// 只渲染 `subset` 里的实体（`None` = 整个场景），其余管线与 `render_pixels` 完全一致：
    /// 同样的真实材质 / glb 网格 / 三光源 / 自发光 / z-buffer。场景树缩略图用它把单个实体
    /// （或它的子树）按真渲染现拍一张照片。
    pub fn render_pixels_subset(
        &self,
        scene: &Scene,
        subset: Option<&BTreeSet<EntityId>>,
        cam: &OrbitCam,
        w: u32,
        h: u32,
    ) -> (Vec<u8>, u32) {
        let (sy, cy) = cam.yaw.to_radians().sin_cos();
        let (sp, cp) = cam.pitch.to_radians().sin_cos();
        let right = [cy, 0.0, -sy];
        let up = [-sp * sy, cp, -sp * cy];
        let fwd = [cp * sy, sp, cp * cy];
        let eye = [
            cam.target[0] - fwd[0] * cam.dist,
            cam.target[1] - fwd[1] * cam.dist,
            cam.target[2] - fwd[2] * cam.dist,
        ];
        self.render_pixels_view(
            scene, subset, eye, right, up, fwd, TAN_HALF_FOV, &self.settings, w, h,
        )
    }

    /// v0.88.0：任意相机基 + 半视场角正切（探针 6 面捕捉用 `tan_half = 1.0`，即 90° 立方体面）/
    /// 显式渲染设置（探针捕捉传简化设置，不污染主设置）；`render_pixels_subset` 是它的 OrbitCam 包装。
    #[allow(clippy::too_many_arguments)]
    fn render_pixels_view(
        &self,
        scene: &Scene,
        subset: Option<&BTreeSet<EntityId>>,
        eye: [f32; 3],
        right: [f32; 3],
        up: [f32; 3],
        fwd: [f32; 3],
        tan_half: f32,
        rs_in: &RenderSettings,
        w: u32,
        h: u32,
    ) -> (Vec<u8>, u32) {
        let w = w.max(1);
        let h = h.max(1);

        // 本次渲染用到的贴图表（材质里存下标，热路径不做 HashMap 查找）。
        let mut tex_list: Vec<&TexImage> = Vec::new();
        let mut tex_index: HashMap<u32, usize> = HashMap::new();
        for tid in [1u32, 2, 3] {
            if let Some(t) = self.textures.get(&tid) {
                tex_index.insert(tid, tex_list.len());
                tex_list.push(t);
            }
        }
        for (tid, t) in &self.textures {
            if !tex_index.contains_key(tid) {
                tex_index.insert(*tid, tex_list.len());
                tex_list.push(t);
            }
        }

        // 1) 场景 → 世界空间三角形（真实网格 / 贴图盒体）。
        let mut mats: Vec<MatLite> = vec![MatLite {
            base: [0.5, 0.5, 0.5],
            metallic: 0.0,
            roughness: 0.8,
            emissive: [0.0; 3],
            emissive_strength: 0.0,
            tex: None,
        }];
        let mut mat_cache: HashMap<u32, u32> = HashMap::new();
        let mut tris: Vec<RTri> = Vec::new();

        for id in scene.entities() {
            if let Some(set) = subset {
                if !set.contains(&id) {
                    continue;
                }
            }
            let Some(ent) = scene.entity(id) else { continue };
            if !ent.visible().unwrap_or(true) {
                continue;
            }
            let asset = match ent.component("render.asset") {
                Some(ComponentValue::Int(v)) if *v > 0 => *v as u32,
                _ => continue,
            };
            let mat = mat_cache.get(&asset).copied().unwrap_or_else(|| {
                let m = self
                    .materials
                    .get(&asset)
                    .cloned()
                    .unwrap_or_else(|| fallback_material(asset));
                let lite = MatLite {
                    base: m.base,
                    metallic: m.metallic,
                    roughness: m.roughness,
                    emissive: m.emissive,
                    emissive_strength: m.emissive_strength,
                    tex: m.texture.and_then(|tid| tex_index.get(&tid).copied()),
                };
                mats.push(lite);
                let idx = (mats.len() - 1) as u32;
                mat_cache.insert(asset, idx);
                idx
            });
            let Ok(aff) = scene.world_transform(id) else { continue };
            let half = match ent.component("render.half_mm") {
                Some(ComponentValue::Vec3i(v)) if v.iter().all(|a| *a > 0) => {
                    [v[0] as f32, v[1] as f32, v[2] as f32]
                }
                _ => [500.0, 500.0, 500.0],
            };
            // 世界基向量列（mm）：world = t + Σ B[axis]·local[axis]。
            let mut b = [[0.0f32; 3]; 3];
            for axis in 0..3 {
                for row in 0..3 {
                    b[axis][row] = aff.linear[row][axis] as f32 / Q30 as f32;
                }
            }
            let t = [
                aff.translation[0] as f32,
                aff.translation[1] as f32,
                aff.translation[2] as f32,
            ];
            // 旋转列 = B 列归一化。
            let mut r = [[0.0f32; 3]; 3];
            for axis in 0..3 {
                let len = (b[axis][0] * b[axis][0]
                    + b[axis][1] * b[axis][1]
                    + b[axis][2] * b[axis][2])
                    .sqrt()
                    .max(1e-9);
                for row in 0..3 {
                    r[axis][row] = b[axis][row] / len;
                }
            }
            let xform = |v: [f32; 3]| -> [f32; 3] {
                let mut o = t;
                for axis in 0..3 {
                    for row in 0..3 {
                        o[row] += b[axis][row] * v[axis];
                    }
                }
                o
            };
            let rot = |n: [f32; 3]| -> [f32; 3] {
                let mut o = [0.0f32; 3];
                for axis in 0..3 {
                    for row in 0..3 {
                        o[row] += r[axis][row] * n[axis];
                    }
                }
                o
            };
            let real = self.materials.get(&asset).cloned();
            let uv_scale = real.as_ref().map(|m| m.uv_scale).unwrap_or(1.0);
            let model_id = real.as_ref().and_then(|m| m.model);
            if let Some(mesh) = model_id.and_then(|mid| self.meshes.get(&mid)) {
                // 真实 glb 网格：按 half_mm 等比装箱。
                let fit = (0..3)
                    .map(|a| {
                        let ext = mesh.min[a]
                            .abs()
                            .max(mesh.max[a].abs())
                            .max(1e-6);
                        half[a] / ext
                    })
                    .fold(f32::INFINITY, f32::min);
                let mut i = 0usize;
                while i + 2 < mesh.idx.len() {
                    let mut tri = RTri {
                        p: [[0.0; 3]; 3],
                        n: [[0.0; 3]; 3],
                        uv: [[0.0; 2]; 3],
                        mat,
                    };
                    let mut ok = true;
                    for k in 0..3 {
                        let vi = mesh.idx[i + k] as usize;
                        let (Some(p), Some(nm), Some(uv)) =
                            (mesh.pos.get(vi), mesh.nrm.get(vi), mesh.uv.get(vi))
                        else {
                            ok = false;
                            break;
                        };
                        tri.p[k] = xform([p[0] * fit, p[1] * fit, p[2] * fit]);
                        tri.n[k] = rot(*nm);
                        tri.uv[k] = [uv[0] * uv_scale, uv[1] * uv_scale];
                    }
                    if ok {
                        tris.push(tri);
                    }
                    i += 3;
                }
                continue;
            }
            // 盒体：6 面 × 2 三角形，UV 按 uv_scale 平铺。
            for face in 0..6 {
                let na = face / 2;
                let sign = if face % 2 == 0 { 1.0f32 } else { -1.0f32 };
                let ta = (na + 1) % 3;
                let tb = (na + 2) % 3;
                let mut corners = [[0.0f32; 3]; 4];
                let mut uvs = [[0.0f32; 2]; 4];
                for (ci, (u, v)) in [(0.0f32, 0.0f32), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
                    .into_iter()
                    .enumerate()
                {
                    let mut local = [0.0f32; 3];
                    local[na] = sign * half[na];
                    local[ta] = (u * 2.0 - 1.0) * half[ta];
                    local[tb] = (v * 2.0 - 1.0) * half[tb];
                    corners[ci] = xform(local);
                    uvs[ci] = [u * uv_scale, (1.0 - v) * uv_scale];
                }
                let mut n_local = [0.0f32; 3];
                n_local[na] = sign;
                let n_world = rot(n_local);
                for (i0, i1, i2) in [(0usize, 1usize, 2usize), (0, 2, 3)] {
                    tris.push(RTri {
                        p: [corners[i0], corners[i1], corners[i2]],
                        n: [n_world; 3],
                        uv: [uvs[i0], uvs[i1], uvs[i2]],
                        mat,
                    });
                }
            }
        }

        // 2) 投影（相机基与半视场角由调用方给出）；做近平面裁剪，贴脸看大三角形也不会整块消失。
        let wf = w as f32;
        let hf = h as f32;
        let aspect = (wf / hf).max(0.05);
        let to_cam = |p: [f32; 3], n: [f32; 3], uv: [f32; 2]| -> CVert {
            let rel = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
            CVert {
                cx: rel[0] * right[0] + rel[1] * right[1] + rel[2] * right[2],
                cy: rel[0] * up[0] + rel[1] * up[1] + rel[2] * up[2],
                cz: rel[0] * fwd[0] + rel[1] * fwd[1] + rel[2] * fwd[2],
                p,
                n,
                uv,
            }
        };
        let project = |v: &CVert| -> SVert {
            let invz = 1.0 / v.cz;
            let ndcx = v.cx / (v.cz * tan_half * aspect);
            let ndcy = v.cy / (v.cz * tan_half);
            SVert {
                sx: (ndcx * 0.5 + 0.5) * wf,
                sy: (0.5 - ndcy * 0.5) * hf,
                invz,
                a: [
                    v.uv[0] * invz,
                    v.uv[1] * invz,
                    v.n[0] * invz,
                    v.n[1] * invz,
                    v.n[2] * invz,
                    v.p[0] * invz,
                    v.p[1] * invz,
                    v.p[2] * invz,
                ],
            }
        };
        let lerp_c = |a: &CVert, b: &CVert, t: f32| -> CVert {
            let m = |x: f32, y: f32| x + (y - x) * t;
            let mut p = [0.0f32; 3];
            let mut n = [0.0f32; 3];
            let mut uv = [0.0f32; 2];
            for k in 0..3 {
                p[k] = m(a.p[k], b.p[k]);
                n[k] = m(a.n[k], b.n[k]);
            }
            for k in 0..2 {
                uv[k] = m(a.uv[k], b.uv[k]);
            }
            CVert {
                cx: m(a.cx, b.cx),
                cy: m(a.cy, b.cy),
                cz: m(a.cz, b.cz),
                p,
                n,
                uv,
            }
        };

        let mut ptris: Vec<PTri> = Vec::with_capacity(tris.len());
        for t in &tris {
            let cv = [
                to_cam(t.p[0], t.n[0], t.uv[0]),
                to_cam(t.p[1], t.n[1], t.uv[1]),
                to_cam(t.p[2], t.n[2], t.uv[2]),
            ];
            let inside = [
                cv[0].cz >= NEAR_MM,
                cv[1].cz >= NEAR_MM,
                cv[2].cz >= NEAR_MM,
            ];
            if !inside[0] && !inside[1] && !inside[2] {
                continue;
            }
            let mut poly: Vec<CVert> = Vec::with_capacity(4);
            if inside[0] && inside[1] && inside[2] {
                poly.extend_from_slice(&cv);
            } else {
                // Sutherland–Hodgman：沿近平面 cz=NEAR_MM 裁成凸多边形。
                for k in 0..3 {
                    let cur = &cv[k];
                    let nxt = &cv[(k + 1) % 3];
                    if inside[k] {
                        poly.push(*cur);
                    }
                    if inside[k] != inside[(k + 1) % 3] {
                        let denom = nxt.cz - cur.cz;
                        if denom.abs() > 1e-6 {
                            let tt = (NEAR_MM - cur.cz) / denom;
                            poly.push(lerp_c(cur, nxt, tt.clamp(0.0, 1.0)));
                        }
                    }
                }
            }
            if poly.len() < 3 {
                continue;
            }
            for k in 1..poly.len() - 1 {
                let a = project(&poly[0]);
                let b = project(&poly[k]);
                let c = project(&poly[k + 1]);
                let minx = a.sx.min(b.sx).min(c.sx).floor() as i32 - 1;
                let maxx = a.sx.max(b.sx).max(c.sx).ceil() as i32 + 1;
                let miny = a.sy.min(b.sy).min(c.sy).floor() as i32 - 1;
                let maxy = a.sy.max(b.sy).max(c.sy).ceil() as i32 + 1;
                if maxx < 0 || maxy < 0 || minx >= w as i32 || miny >= h as i32 {
                    continue;
                }
                let bbox = [
                    minx.max(0),
                    miny.max(0),
                    maxx.min(w as i32 - 1),
                    maxy.min(h as i32 - 1),
                ];
                if bbox[0] > bbox[2] || bbox[1] > bbox[3] {
                    continue;
                }
                let area = (b.sx - a.sx) * (c.sy - a.sy) - (b.sy - a.sy) * (c.sx - a.sx);
                if area.abs() < 0.05 {
                    continue;
                }
                ptris.push(PTri {
                    a,
                    b,
                    c,
                    mat: t.mat,
                    bbox,
                });
            }
        }        // 按 bbox 最小 y 排序：扫描带可以提前 break（小优化，不改变结果）。
        ptris.sort_by_key(|p| p.bbox[1]);

        // 3) 多线程按扫描带光栅化（线性 HDR RGB f32，每像素 3 个通道）。
        let mut hdr = vec![0.0f32; (w as usize) * (h as usize) * 3];
        let mut depth = vec![0.0f32; (w as usize) * (h as usize)];
        // v0.82.0：SSAO 用的视空间法线（3 通道）与非自发光权重（1 通道）。
        let mut normals = vec![0.0f32; (w as usize) * (h as usize) * 3];
        let mut ao_w = vec![0.0f32; (w as usize) * (h as usize)];
        // v0.86.0：SSR 用的每像素材质缓冲 [roughness, metallic]（默认粗糙 1.0 = 不反光）。
        let mut gloss = vec![0.0f32; (w as usize) * (h as usize) * 2];
        for c in gloss.chunks_exact_mut(2) {
            c[0] = 1.0;
        }
        let n_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8);
        let bands = n_threads.min(h as usize).max(1);
        let band_rows = (h as usize + bands - 1) / bands;
        let rs = rs_in.clone().sanitized();
        // v0.85.0：HDRI 环境（IBL 开、强度 > 0、路径与已加载一致才启用）。
        let env_active = if rs.ibl
            && rs.ibl_strength > 0.001
            && !rs.hdri.is_empty()
            && self.env_loaded_path == rs.hdri
        {
            self.env_map.as_ref()
        } else {
            None
        };
        // v0.88.0：反射探针（开启且探针环境与当前场景 / 位置 / HDRI 参数一致）驱动着色用环境；
        // 天空背景、雾色仍走上面的 `env_active`（HDRI / 程序化背景）。
        let probe_active = rs.probe
            && self.probe_map.is_some()
            && self.probe_key == Some(Self::probe_key_of(scene, &rs));
        let shade_env = if probe_active {
            self.probe_map.as_ref()
        } else {
            env_active
        };
        // 先把 HDRI 天空按相机射线预填进 HDR 背景（被几何覆盖的像素后面会被光栅化覆盖）。
        // 天空是低频渐变，按半分辨率取样再双线性放大，省 3/4 的射线三角运算。
        if let Some(env) = env_active {
            let wf = w as f32;
            let hf = h as f32;
            let aspect = (wf / hf).max(0.05);
            let hw = (w as usize / 2).max(1);
            let hh = (h as usize / 2).max(1);
            let mut sky = vec![[0.0f32; 3]; hw * hh];
            for hy in 0..hh {
                let sy = (hy as f32 + 0.5) * (h as f32 / hh as f32);
                let ndcy = (1.0 - 2.0 * sy / hf) * tan_half;
                for hx in 0..hw {
                    let sx = (hx as f32 + 0.5) * (w as f32 / hw as f32);
                    let ndcx = (2.0 * sx / wf - 1.0) * tan_half * aspect;
                    let mut d = [
                        fwd[0] + right[0] * ndcx + up[0] * ndcy,
                        fwd[1] + right[1] * ndcx + up[1] * ndcy,
                        fwd[2] + right[2] * ndcx + up[2] * ndcy,
                    ];
                    let dl = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
                    d = [d[0] / dl, d[1] / dl, d[2] / dl];
                    // v0.86.0：HDRI 旋转角对齐主光 + HDRI 亮度只缩放环境天空。
                    let c = env.sample_dir(env_rotate_dir(d, rs.hdri_rot));
                    let ex = rs.hdri_exposure;
                    sky[hy * hw + hx] = [
                        (c[0] * ex).clamp(0.0, 64.0),
                        (c[1] * ex).clamp(0.0, 64.0),
                        (c[2] * ex).clamp(0.0, 64.0),
                    ];
                }
            }
            let sxk = hw as f32 / w as f32;
            let syk = hh as f32 / h as f32;
            for y in 0..h as usize {
                let fy = ((y as f32 + 0.5) * syk - 0.5).clamp(0.0, hh as f32 - 1.0);
                let y0 = fy.floor() as usize;
                let y1 = (y0 + 1).min(hh - 1);
                let ty = fy - y0 as f32;
                for x in 0..w as usize {
                    let fx = ((x as f32 + 0.5) * sxk - 0.5).clamp(0.0, hw as f32 - 1.0);
                    let x0 = fx.floor() as usize;
                    let x1 = (x0 + 1).min(hw - 1);
                    let tx = fx - x0 as f32;
                    let p00 = sky[y0 * hw + x0];
                    let p10 = sky[y0 * hw + x1];
                    let p01 = sky[y1 * hw + x0];
                    let p11 = sky[y1 * hw + x1];
                    let o = (y * w as usize + x) * 3;
                    for k in 0..3 {
                        let top = p00[k] + (p10[k] - p00[k]) * tx;
                        let bot = p01[k] + (p11[k] - p01[k]) * tx;
                        hdr[o + k] = top + (bot - top) * ty;
                    }
                }
            }
        }
        // v0.81.0：主光方向阴影图（关掉阴影或强度为 0 时跳过整个构建）。
        // v0.91.0：阴影图只随世界三角形与固定主光变化、与相机无关 → 按三角形指纹缓存复用（命中时 ≈0 ms）。
        let t_shadow = Instant::now();
        let shadow_enabled = rs.shadows && rs.shadow_strength > 0.001;
        if shadow_enabled {
            let key = shadow_cache_key(&tris);
            let mut cache = self.shadow_cache.borrow_mut();
            let hit = matches!(cache.as_ref(), Some((k, _)) if *k == key);
            if !hit {
                *cache = ShadowMap::build(&tris).map(|sm| (key, sm));
            }
        }
        let shadow_guard = self.shadow_cache.borrow();
        let shadow: Option<&ShadowMap> = if shadow_enabled {
            shadow_guard.as_ref().map(|(_, sm)| sm)
        } else {
            None
        };
        let ms_shadow = t_shadow.elapsed().as_secs_f32() * 1000.0;
        let ctx = RasterCtx {
            w: w as i32,
            h: h as i32,
            eye,
            cam_r: right,
            cam_u: up,
            cam_f: fwd,
            tris: &ptris,
            mats: &mats,
            texs: &tex_list,
            shadow,
            shadow_strength: rs.shadow_strength,
            shadow_softness: rs.shadow_softness,
            env: shade_env,
            ibl_strength: if rs.ibl {
                rs.ibl_strength
            } else if probe_active {
                1.0
            } else {
                0.0
            },
            env_rot: rs.hdri_rot,
            env_exp: rs.hdri_exposure,
        };
        let t_raster = Instant::now();
        std::thread::scope(|scope| {
            let color_chunks = hdr.chunks_mut(band_rows * (w as usize) * 3);
            let depth_chunks = depth.chunks_mut(band_rows * (w as usize));
            let normal_chunks = normals.chunks_mut(band_rows * (w as usize) * 3);
            let ao_chunks = ao_w.chunks_mut(band_rows * (w as usize));
            let gloss_chunks = gloss.chunks_mut(band_rows * (w as usize) * 2);
            for (bi, ((((cb, db), nb), ab), gb)) in color_chunks
                .zip(depth_chunks)
                .zip(normal_chunks)
                .zip(ao_chunks)
                .zip(gloss_chunks)
                .enumerate()
            {
                let y0 = bi * band_rows;
                scope.spawn(move || ctx.raster_band(y0, cb, db, nb, ab, gb));
            }
        });
        let ms_raster = t_raster.elapsed().as_secs_f32() * 1000.0;
        // 3.5) 屏幕空间环境光遮蔽（v0.82.0）：在 HDR 进后处理前乘进去。
        let t_ssao = Instant::now();
        if rs.ssao && rs.ssao_strength > 0.001 {
            apply_ssao(&mut hdr, &depth, &normals, &ao_w, w, h, rs.ssao_strength);
        }
        let ms_ssao = t_ssao.elapsed().as_secs_f32() * 1000.0;
        // 3.6) 屏幕空间反射（v0.86.0）：光滑 / 金属表面反射屏幕内可见的场景几何。
        // v0.93.0：光追反射开启时替代 SSR（避免同一高光被两种反射重复叠加）。
        let rt_enabled = rs.raytrace && rs.rt_strength > 0.001;
        let t_ssr = Instant::now();
        if !rt_enabled && rs.ssr && rs.ssr_strength > 0.001 {
            apply_ssr(&mut hdr, &depth, &normals, &gloss, w, h, rs.ssr_strength);
        }
        let ms_ssr = t_ssr.elapsed().as_secs_f32() * 1000.0;
        // 3.6b) 光线追踪反射（v0.93.0）：BVH 按三角形指纹缓存（与阴影图同键），命中按材质 + 阴影着色。
        let t_rt = Instant::now();
        if rt_enabled {
            let key = shadow_cache_key(&tris);
            let mut cache = self.rt_cache.borrow_mut();
            let hit = matches!(cache.as_ref(), Some((k, _)) if *k == key);
            if !hit {
                *cache = RtBvh::build(&tris).map(|b| (key, b));
            }
        } else if self.rt_cache.borrow().is_some() {
            *self.rt_cache.borrow_mut() = None;
        }
        if rt_enabled {
            let guard = self.rt_cache.borrow();
            if let Some((_, bvh)) = guard.as_ref() {
                apply_raytrace(
                    &mut hdr,
                    &depth,
                    &normals,
                    &gloss,
                    w,
                    h,
                    rs.rt_strength,
                    eye,
                    right,
                    up,
                    fwd,
                    bvh,
                    &mats,
                    &tex_list,
                    shadow,
                    rs.shadow_strength,
                    rs.shadow_softness,
                    shade_env,
                    if rs.ibl {
                        rs.ibl_strength
                    } else if probe_active {
                        1.0
                    } else {
                        0.0
                    },
                    rs.hdri_rot,
                    rs.hdri_exposure,
                );
            }
        }
        let ms_rt = t_rt.elapsed().as_secs_f32() * 1000.0;
        // 3.7) 大气雾（v0.87.0）：距离雾 + 指数高度衰减 + 太阳前向散射，只雾化几何像素。
        let t_fog = Instant::now();
        if rs.fog && rs.fog_density > 0.001 {
            apply_atmosphere_fog(&mut hdr, &depth, w, h, &rs, eye, right, up, fwd, env_active);
        }
        let ms_fog = t_fog.elapsed().as_secs_f32() * 1000.0;
        // 3.7b) 天气（v0.94.0）：物理帧 → 云层 / 相态调色 / 迎雪面积雪 / 能见度雾化 + 3D 深度测试雨雪粒子。
        // 缩略图（subset）不叠加天气；反射探针 / 默认晴帧 inactive 时整段跳过（逐字节不变）。
        let t_weather = Instant::now();
        let weather_frame = crate::weather::WeatherFrame::from_settings(&rs);
        let mut weather_on = false;
        if subset.is_none() && weather_frame.active() {
            crate::weather_render::apply_weather(
                &mut hdr,
                &depth,
                &normals,
                w,
                h,
                eye,
                right,
                up,
                fwd,
                TAN_HALF_FOV,
                &weather_frame,
                env_active.is_some(),
            );
            weather_on = true;
        }
        let ms_weather = if weather_on {
            t_weather.elapsed().as_secs_f32() * 1000.0
        } else {
            0.0
        };
        // 3.8) 体积光（v0.92.0）：亮像素朝主光屏幕位置径向拖出光束，1/4 分辨率算完叠回 HDR。
        let t_rays = Instant::now();
        if rs.godrays && rs.godray_strength > 0.001 {
            apply_godrays(&mut hdr, w, h, rs.godray_strength);
        }
        let ms_rays = t_rays.elapsed().as_secs_f32() * 1000.0;
        // 4) 后处理：曝光 → 泛光 → 暗角 → 色调映射 → sRGB8（v0.80.0）。
        //    v0.85.0：HDRI 启用时背景已预填天空辐射，走 env_bg 分支。
        //    v0.95.0：天气启用时天空已由 apply_weather 写进 HDR（即使没开 HDRI / IBL），
        //    后处理必须把它当不透明背景读出，否则会被 bg 程序化暮色渐变盖掉。
        let t_post = Instant::now();
        let rgba = post_process_impl(
            &hdr,
            &depth,
            w,
            h,
            &self.settings,
            env_active.is_some() || weather_on,
        );
        let ms_post = t_post.elapsed().as_secs_f32() * 1000.0;
        // v0.90.0：分阶段耗时（光栅 / 阴影图 / SSAO / SSR / 大气雾 / 后处理；v0.92 加体积光 / 光追；v0.94 加天气）。
        self.pass_ms.set([
            ms_raster, ms_shadow, ms_ssao, ms_ssr, ms_fog, ms_post, ms_rays, ms_rt, ms_weather,
        ]);

        (rgba, ptris.len() as u32)
    }
}

/// v0.95.0：天气动画动态分辨率步进（纯函数）。
/// `cur` = 当前倍率；`ms` = 上一帧实测耗时。目标 30 fps（33 ms）：
/// 28–37 ms 死区不动；超预算按 sqrt(33/ms) 收缩、富余同式放大；
/// 单帧变化限幅 [0.80, 1.05]，最终夹在 [0.30, 1.0]。
fn weather_anim_scale_step(cur: f32, ms: f32) -> f32 {
    if !cur.is_finite() || cur <= 0.0 || !ms.is_finite() || ms <= 0.0 {
        return 1.0;
    }
    if (28.0..=37.0).contains(&ms) {
        return cur.clamp(0.30, 1.0);
    }
    let ratio = (33.0 / ms).sqrt().clamp(0.80, 1.05);
    (cur * ratio).clamp(0.30, 1.0)
}

fn cam_key(cam: &OrbitCam) -> [u32; 6] {
    [
        cam.yaw.to_bits(),
        cam.pitch.to_bits(),
        cam.dist.to_bits(),
        cam.target[0].to_bits(),
        cam.target[1].to_bits(),
        cam.target[2].to_bits(),
    ]
}

/// 场景指纹：任何实体可见性 / render.asset / half_mm / 世界变换变了都要重渲。
fn scene_sig(scene: &Scene) -> u64 {
    let mut h = DefaultHasher::new();
    let ents = scene.entities();
    ents.len().hash(&mut h);
    for id in ents {
        id.get().hash(&mut h);
        if let Some(ent) = scene.entity(id) {
            ent.visible().unwrap_or(true).hash(&mut h);
            let asset = match ent.component("render.asset") {
                Some(ComponentValue::Int(v)) => *v,
                _ => 0,
            };
            asset.hash(&mut h);
            if let Some(ComponentValue::Vec3i(v)) = ent.component("render.half_mm") {
                for x in v {
                    (*x as f32).to_bits().hash(&mut h);
                }
            }
        }
        if let Ok(aff) = scene.world_transform(id) {
            for v in aff.translation {
                v.hash(&mut h);
            }
            for row in aff.linear {
                for v in row {
                    v.hash(&mut h);
                }
            }
        }
    }
    h.finish()
}

#[derive(Clone, Copy)]
struct RasterCtx<'a> {
    w: i32,
    h: i32,
    eye: [f32; 3],
    /// 相机基（世界空间单位向量）：right / up / forward，用于把法线转到视空间给 SSAO。
    cam_r: [f32; 3],
    cam_u: [f32; 3],
    cam_f: [f32; 3],
    tris: &'a [PTri],
    mats: &'a [MatLite],
    texs: &'a [&'a TexImage],
    shadow: Option<&'a ShadowMap>,
    shadow_strength: f32,
    shadow_softness: f32,
    /// v0.85.0：HDRI 环境贴图（None = 程序化天空）。
    env: Option<&'a EnvMap>,
    ibl_strength: f32,
    /// v0.86.0：HDRI 旋转角（度）与亮度（影响 IBL 辐照 / 高光）。
    env_rot: f32,
    env_exp: f32,
}

impl RasterCtx<'_> {
    fn raster_band(
        &self,
        y0: usize,
        color_band: &mut [f32],
        depth_band: &mut [f32],
        normal_band: &mut [f32],
        ao_band: &mut [f32],
        gloss_band: &mut [f32],
    ) {
        let w = self.w;
        let rows = depth_band.len() / w as usize;
        let y_start = y0 as i32;
        let y_end = (y0 + rows) as i32 - 1;
        for t in self.tris {
            if t.bbox[1] > y_end {
                break;
            }
            if t.bbox[3] < y_start {
                continue;
            }
            let ys = t.bbox[1].max(y_start);
            let ye = t.bbox[3].min(y_end);
            let mat = &self.mats[t.mat as usize];
            let tex = mat.tex.map(|i| self.texs[i]);
            let (a, b, c) = (t.a, t.b, t.c);
            let area = (b.sx - a.sx) * (c.sy - a.sy) - (b.sy - a.sy) * (c.sx - a.sx);
            let inv_area = 1.0 / area;
            for py in ys..=ye {
                let fy = py as f32 + 0.5;
                let row = (py - y_start) as usize;
                let drow = &mut depth_band[row * w as usize..(row + 1) * w as usize];
                let crow = &mut color_band[row * w as usize * 3..(row + 1) * w as usize * 3];
                let nrow = &mut normal_band[row * w as usize * 3..(row + 1) * w as usize * 3];
                let arow = &mut ao_band[row * w as usize..(row + 1) * w as usize];
                let grow = &mut gloss_band[row * w as usize * 2..(row + 1) * w as usize * 2];
                let fx0 = t.bbox[0] as f32 + 0.5;
                for px in t.bbox[0]..=t.bbox[2] {
                    let fx = px as f32 + 0.5;
                    let w0 = ((b.sx - fx) * (c.sy - fy) - (b.sy - fy) * (c.sx - fx)) * inv_area;
                    let w1 = ((c.sx - fx) * (a.sy - fy) - (c.sy - fy) * (a.sx - fx)) * inv_area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let _ = fx0;
                    let invz = w0 * a.invz + w1 * b.invz + w2 * c.invz;
                    let xi = px as usize;
                    if invz <= drow[xi] {
                        continue;
                    }
                    drow[xi] = invz;
                    let z = 1.0 / invz;
                    // 透视校正插值属性。
                    let mut att = [0.0f32; 8];
                    for k in 0..8 {
                        att[k] = (w0 * a.a[k] + w1 * b.a[k] + w2 * c.a[k]) * z;
                    }
                    let uv = [att[0], att[1]];
                    let n = [att[2], att[3], att[4]];
                    let pos = [att[5], att[6], att[7]];
                    let (col, ao_w) = shade(
                        mat,
                        tex,
                        uv,
                        n,
                        pos,
                        self.eye,
                        self.shadow,
                        self.shadow_strength,
                        self.shadow_softness,
                        self.env,
                        self.ibl_strength,
                        self.env_rot,
                        self.env_exp,
                    );
                    let o = px as usize * 3;
                    crow[o] = col[0].clamp(0.0, 64.0);
                    crow[o + 1] = col[1].clamp(0.0, 64.0);
                    crow[o + 2] = col[2].clamp(0.0, 64.0);
                    // 视空间法线 + 非自发光权重（后面的 SSAO 用）。
                    let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
                    let nn = [n[0] / nl, n[1] / nl, n[2] / nl];
                    nrow[o] = nn[0] * self.cam_r[0] + nn[1] * self.cam_r[1] + nn[2] * self.cam_r[2];
                    nrow[o + 1] = nn[0] * self.cam_u[0] + nn[1] * self.cam_u[1] + nn[2] * self.cam_u[2];
                    nrow[o + 2] = nn[0] * self.cam_f[0] + nn[1] * self.cam_f[1] + nn[2] * self.cam_f[2];
                    arow[xi] = ao_w;
                    // v0.86.0：记录材质粗糙度 / 金属度给 SSR（背景保持默认 [1.0, 0.0]）。
                    grow[xi * 2] = mat.roughness.clamp(0.0, 1.0);
                    grow[xi * 2 + 1] = mat.metallic.clamp(0.0, 1.0);
                }
            }
        }
        // 其余未覆盖像素 alpha 由 rgba 初始化为 0 保证。
        let _ = self.h;
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
/// 程序化 IBL 环境辐照（线性空间）：按法线方向在「地面反弹 / 暮色地平 / 蓝天顶」之间插值。
fn env_irradiance(n: [f32; 3]) -> [f32; 3] {
    let t = (n[1].clamp(-1.0, 1.0) * 0.5 + 0.5).clamp(0.0, 1.0);
    let ground = [0.085, 0.080, 0.095];
    let horizon = [0.30, 0.24, 0.30];
    let zenith = [0.14, 0.19, 0.36];
    let lerp3 = |a: [f32; 3], b: [f32; 3], k: f32| -> [f32; 3] {
        [
            a[0] + (b[0] - a[0]) * k,
            a[1] + (b[1] - a[1]) * k,
            a[2] + (b[2] - a[2]) * k,
        ]
    };
    if t < 0.5 {
        lerp3(ground, horizon, t * 2.0)
    } else {
        lerp3(horizon, zenith, (t - 0.5) * 2.0)
    }
}

/// 程序化 IBL 环境反射：天空渐变 + 主光太阳光斑；粗糙度越高光斑越宽越弱。
fn env_specular(dir: [f32; 3], roughness: f32) -> [f32; 3] {
    let y = dir[1].clamp(-1.0, 1.0);
    let ground = [0.10, 0.095, 0.11];
    let horizon = [0.46, 0.33, 0.36];
    let zenith = [0.16, 0.22, 0.44];
    let base = if y < 0.0 {
        let k = (-y).clamp(0.0, 1.0);
        [
            horizon[0] + (ground[0] - horizon[0]) * k,
            horizon[1] + (ground[1] - horizon[1]) * k,
            horizon[2] + (ground[2] - horizon[2]) * k,
        ]
    } else {
        let k = y.powf(0.65);
        [
            horizon[0] + (zenith[0] - horizon[0]) * k,
            horizon[1] + (zenith[1] - horizon[1]) * k,
            horizon[2] + (zenith[2] - horizon[2]) * k,
        ]
    };
    let l = (KEY_DIR[0] * KEY_DIR[0] + KEY_DIR[1] * KEY_DIR[1] + KEY_DIR[2] * KEY_DIR[2])
        .sqrt()
        .max(1e-6);
    let ld = [KEY_DIR[0] / l, KEY_DIR[1] / l, KEY_DIR[2] / l];
    let s = (dir[0] * ld[0] + dir[1] * ld[1] + dir[2] * ld[2]).max(0.0);
    let ro = roughness.clamp(0.0, 1.0);
    let exp = 6.0 + (1.0 - ro).powi(2) * 150.0;
    let lobe = s.powf(exp) * (0.35 + 0.65 * (1.0 - ro));
    let sun = [1.45, 1.32, 1.12];
    [
        base[0] + sun[0] * lobe,
        base[1] + sun[1] * lobe,
        base[2] + sun[2] * lobe,
    ]
}

fn shade(
    mat: &MatLite,
    tex: Option<&TexImage>,
    uv: [f32; 2],
    n: [f32; 3],
    pos: [f32; 3],
    eye: [f32; 3],
    shadow: Option<&ShadowMap>,
    shadow_strength: f32,
    shadow_softness: f32,
    env: Option<&EnvMap>,
    ibl_strength: f32,
    env_rot: f32,
    env_exp: f32,
) -> ([f32; 3], f32) {
    let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
    let nn = [n[0] / nl, n[1] / nl, n[2] / nl];
    let mut base = mat.base;
    if let Some(t) = tex {
        let c = t.sample(uv[0], uv[1]);
        base = [base[0] * c[0], base[1] * c[1], base[2] * c[2]];
    }
    let dk_raw = (nn[0] * KEY_DIR[0] + nn[1] * KEY_DIR[1] + nn[2] * KEY_DIR[2]).max(0.0);
    // v0.81.0：主光被挡时只压直射（漫反射 + 高光），环境光 / 补光 / 背光保持。
    let dk = if dk_raw > 0.0 {
        match shadow {
            Some(sm) => dk_raw * (1.0 - shadow_strength * (1.0 - sm.sample(pos, nn, shadow_softness))),
            None => dk_raw,
        }
    } else {
        0.0
    };
    let df = (nn[0] * FILL_DIR[0] + nn[1] * FILL_DIR[1] + nn[2] * FILL_DIR[2]).max(0.0);
    let db = (nn[0] * BACK_DIR[0] + nn[1] * BACK_DIR[1] + nn[2] * BACK_DIR[2]).max(0.0);
    let g = 0.5 - 0.5 * nn[1];
    let mut amb = [0.27 + 0.05 * g, 0.265 + 0.04 * g, 0.26 + 0.03 * g];
    // v0.84.0：IBL 环境光——用程序化天空辐照替换大部分固定环境光（强度 0 = 原固定环境光）。
    // v0.85.0：加载了 HDRI 时改用 HDRI 辐照度图（余弦加权积分）。
    if ibl_strength > 0.001 {
        let s_ibl = ibl_strength.clamp(0.0, 2.0);
        let irr = match env {
            // v0.86.0：HDRI 旋转对齐（法线转到环境局部空间）+ 亮度缩放。
            Some(e) => {
                let v = e.irradiance(env_rotate_dir(nn, env_rot));
                [v[0] * env_exp, v[1] * env_exp, v[2] * env_exp]
            }
            None => env_irradiance(nn),
        };
        let keep = (1.0 - 0.65 * s_ibl.min(1.0)).max(0.0);
        for k in 0..3 {
            amb[k] = amb[k] * keep + irr[k] * s_ibl * 0.95;
        }
    }

    let mut out = [0.0f32; 3];
    for k in 0..3 {
        let light = amb[k] + KEY_COL[k] * dk * 1.05 + FILL_COL[k] * df * 0.35 + BACK_COL[k] * db * 0.34;
        out[k] = base[k] * light + mat.emissive[k] * mat.emissive_strength * 0.85;
    }

    // 关键词高光（Blinn-Phong，粗糙度越高越散、越弱）。
    let vx = eye[0] - pos[0];
    let vy = eye[1] - pos[1];
    let vz = eye[2] - pos[2];
    let vl = (vx * vx + vy * vy + vz * vz).sqrt().max(1e-6);
    let half_vec = [
        (KEY_DIR[0] + vx / vl) * 0.5,
        (KEY_DIR[1] + vy / vl) * 0.5,
        (KEY_DIR[2] + vz / vl) * 0.5,
    ];
    let hl = (half_vec[0] * half_vec[0] + half_vec[1] * half_vec[1] + half_vec[2] * half_vec[2])
        .sqrt()
        .max(1e-6);
    let ndh = ((nn[0] * half_vec[0] + nn[1] * half_vec[1] + nn[2] * half_vec[2]) / hl).max(0.0);
    let shin = 2.0 + (1.0 - mat.roughness).powi(2) * 220.0;
    let spec = ndh.powf(shin) * dk * (0.10 + mat.metallic * 0.70) * 0.9;
    for k in 0..3 {
        out[k] += spec * KEY_COL[k];
    }
    // v0.84.0：IBL 高光——按粗糙度采样程序化环境反射（天空渐变 + 太阳光斑）× Fresnel。
    if ibl_strength > 0.001 {
        let s_ibl = ibl_strength.clamp(0.0, 2.0);
        let vn = [vx / vl, vy / vl, vz / vl];
        let ndv = (nn[0] * vn[0] + nn[1] * vn[1] + nn[2] * vn[2]).clamp(0.0, 1.0);
        let mut refl = [
            2.0 * ndv * nn[0] - vn[0],
            2.0 * ndv * nn[1] - vn[1],
            2.0 * ndv * nn[2] - vn[2],
        ];
        let rl = (refl[0] * refl[0] + refl[1] * refl[1] + refl[2] * refl[2]).sqrt().max(1e-6);
        refl = [refl[0] / rl, refl[1] / rl, refl[2] / rl];
        let ro = mat.roughness.clamp(0.0, 1.0);
        let es = match env {
            Some(e) => {
                let v = e.specular(env_rotate_dir(refl, env_rot), ro);
                [v[0] * env_exp, v[1] * env_exp, v[2] * env_exp]
            }
            None => env_specular(refl, ro),
        };
        let fres_pow = (1.0 - ndv).powi(5);
        let rough_keep = 1.0 - 0.35 * ro;
        for k in 0..3 {
            let f0 = 0.04 * (1.0 - mat.metallic.clamp(0.0, 1.0)) + base[k] * mat.metallic.clamp(0.0, 1.0);
            let fres = f0 + (1.0 - f0) * fres_pow;
            out[k] += es[k] * fres * s_ibl * rough_keep;
        }
    }
    // SSAO 权重：自发光占总亮度的比例越高，遮蔽影响越小（发光水晶保持亮）。
    let mut em_lum = 0.0f32;
    let mut tot_lum = 0.0f32;
    for k in 0..3 {
        em_lum += (mat.emissive[k] * mat.emissive_strength * 0.85).max(0.0);
        tot_lum += out[k].max(0.0);
    }
    let ao_w = if tot_lum > 1e-4 {
        (1.0 - (em_lum / tot_lum).clamp(0.0, 1.0)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (out, ao_w)
}

/// 平滑色调映射（线性 → 显示前压一下高光，避免自发光水晶直接爆成纯白）。
#[allow(dead_code)]
fn tonemap(x: f32) -> f32 {
    let x = x.max(0.0);
    x * (2.51 * x + 0.03) / (x * (2.43 * x + 0.59) + 0.14)
}

#[allow(dead_code)]
fn color32(c: [f32; 3]) -> Color32 {
    Color32::from_rgb(lin_to_srgb8(c[0]), lin_to_srgb8(c[1]), lin_to_srgb8(c[2]))
}

#[allow(dead_code)]
fn paint_marker(painter: &egui::Painter, p: Pos2, col: Color32) {
    painter.circle_filled(p, 3.0, col);
}

#[cfg(test)]
mod tests {
    use super::*;
    use trit_editor::SceneEditCommand;

    fn assets_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
    }

    #[test]
    fn loads_real_assets_json_textures_and_glb_mesh() {
        let r = SceneRenderer::new(Some(&assets_dir()));
        assert_eq!(r.material_count(), 10, "assets.json 应有 10 个材质（1,2,10..=17）");
        assert!(r.textures.contains_key(&1) && r.textures.contains_key(&2) && r.textures.contains_key(&3));
        let mesh = r.meshes.get(&1).expect("应载入 models/crystal_sentinel.glb");
        assert_eq!(mesh.pos.len(), 6);
        assert_eq!(mesh.idx.len(), 24);
        assert!((mesh.max[1] - 0.3).abs() < 1e-4, "glb 晶锥半高 0.3：{:?}", mesh.max);
        let m = &r.materials[&10];
        assert!(m.model == Some(1) && m.texture == Some(3) && m.emissive_strength > 1.0);
        let floor = &r.materials[&1];
        assert_eq!(floor.texture, Some(1));
        assert!((floor.uv_scale - 8.0).abs() < 1e-4);
    }

    #[test]
    fn renders_real_scene_with_coverage_and_emissive_crystals() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let r = SceneRenderer::new(Some(&assets_dir()));
        // 靠近看水晶（默认 60 m 距离下 180 mm 水晶只有 1 px 高）。
        let mut cam = k.cam;
        cam.dist = 18_000.0;
        let (rgba, tris) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        assert_eq!(rgba.len(), 320 * 220 * 4);
        assert!(tris > 100, "应生成上百个三角形，实际 {tris}");
        let mut covered = 0usize;
        let mut bright_cyan = 0usize;
        let mut colors = std::collections::HashSet::new();
        for px in rgba.chunks_exact(4) {
            if px[3] > 0 {
                covered += 1;
                if px[2] > 180 && px[1] > 150 && px[0] < 190 {
                    bright_cyan += 1;
                }
                colors.insert([px[0], px[1], px[2]]);
            }
        }
        let total = 320 * 220;
        assert!(covered > total / 6, "场景应覆盖至少 1/6 画面，实际 {covered}/{total}");
        assert!(covered < total, "背景应保持透明（alpha=0），不能铺满");
        assert!(colors.len() > 60, "应有丰富明暗与贴图颜色，实际只有 {} 种", colors.len());
        assert!(bright_cyan >= 20, "自发光水晶应出现亮青色像素，实际 {bright_cyan}");
    }

    #[test]
    fn render_key_changes_with_camera_and_scene_edit() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let mut k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let s0 = scene_sig(k.doc.scene());
        let c0 = cam_key(&k.cam);
        let mut cam = k.cam;
        cam.yaw += 5.0;
        assert_ne!(cam_key(&cam), c0);
        // 改一个实体的 Transform → 场景指纹变
        let id = k.doc.scene().entities()[0];
        let mut tr = k.doc.scene().transform(id).unwrap();
        tr.translation_mm[0] += 500;
        k.doc
            .apply(SceneEditCommand::SetTransform {
                entity: id,
                transform: tr,
            })
            .unwrap();
        assert_ne!(scene_sig(k.doc.scene()), s0);
    }
    #[test]
    fn s83_postprocess_exposure_tonemap_bloom_bg_and_vignette() {
        let (w, h) = (32u32, 24u32);
        let n = (w * h) as usize;
        // 中央 10x10 几何块（线性 HDR 0.4 / 0.3 / 0.2），其余透明。
        let mut hdr = vec![0.0f32; n * 3];
        let mut depth = vec![0.0f32; n];
        for y in 7..17 {
            for x in 11..21 {
                let i = (y * w + x) as usize;
                depth[i] = 1.0;
                hdr[i * 3] = 0.4;
                hdr[i * 3 + 1] = 0.3;
                hdr[i * 3 + 2] = 0.2;
            }
        }
        let center = ((12 * w + 16) * 4) as usize;
        let corner = 0usize;
        // 干净预设：不 tonemap、无泛光 / 暗角；几何不透明、背景透明
        let clean = RenderSettings::preset(3);
        let img = post_process(&hdr, &depth, w, h, &clean);
        assert_eq!(img.len(), n * 4);
        assert_eq!(img[center + 3], 255);
        assert_eq!(img[corner + 3], 0, "透明背景 alpha 必须保持 0");
        // 曝光翻倍 → 绿色通道明显变亮
        let mut bright = clean.clone();
        bright.exposure = 2.0;
        let img_b = post_process(&hdr, &depth, w, h, &bright);
        assert!(img_b[center + 1] > img[center + 1] + 20);
        // 色调映射：高光 3.0 线性经 ACES 压到 <1.0 → 比直接截断到 255 暗
        let mut hdr_hi = hdr.clone();
        let ci = (12 * w + 16) as usize * 3;
        hdr_hi[ci + 1] = 1.2;
        let mut tm = clean.clone();
        tm.tonemap = true;
        let img_c = post_process(&hdr_hi, &depth, w, h, &clean);
        let img_t = post_process(&hdr_hi, &depth, w, h, &tm);
        assert_eq!(img_c[center + 1], 255, "不 tonemap 时 1.2 直接截断到 255");
        assert!(img_t[center + 1] < 250 && img_t[center + 1] > 180);
        // 泛光：打开背景后，几何块边缘外侧背景被泛光提亮
        let bg_clean = RenderSettings {
            bg: 2,
            ..clean.clone()
        };
        let bg_bloom = RenderSettings {
            bg: 2,
            bloom: 1.5,
            bloom_threshold: 0.15,
            ..clean.clone()
        };
        let a = post_process(&hdr, &depth, w, h, &bg_clean);
        let b = post_process(&hdr, &depth, w, h, &bg_bloom);
        let beside = ((12 * w + 22) * 4) as usize; // 几何块右侧 2px 的背景像素
        assert_eq!(a[beside + 3], 255, "不透明背景 alpha = 255");
        let sa: u32 = a[beside..beside + 3].iter().map(|v| *v as u32).sum();
        let sb: u32 = b[beside..beside + 3].iter().map(|v| *v as u32).sum();
        assert!(sb > sa + 8, "泛光应外溢到相邻背景像素：{sa} -> {sb}");
        // 暗角：四角背景比中央背景暗
        let vig = RenderSettings {
            bg: 2,
            vignette: 0.8,
            ..clean.clone()
        };
        let v = post_process(&hdr, &depth, w, h, &vig);
        assert!((v[corner] as u32) < (v[center] as u32));
        // 尺寸不匹配返回空
        assert!(post_process(&hdr[..3], &depth, w, h, &clean).is_empty());
    }

    fn quad_y(y: f32, half: f32, n: [f32; 3]) -> [RTri; 2] {
        let p = [
            [-half, y, -half],
            [half, y, -half],
            [half, y, half],
            [-half, y, half],
        ];
        [
            RTri {
                p: [p[0], p[1], p[2]],
                n: [n; 3],
                uv: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
                mat: 0,
            },
            RTri {
                p: [p[0], p[2], p[3]],
                n: [n; 3],
                uv: [[0.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                mat: 0,
            },
        ]
    }

    #[test]
    fn s84_shadow_map_occludes_under_blocker_and_avoids_self_shadow() {
        // 地面 y=0（±800mm）+ 悬空遮挡板 y=200（±200mm），主光从 KEY_DIR 方向照下来。
        let mut tris = Vec::new();
        tris.extend(quad_y(0.0, 800.0, [0.0, 1.0, 0.0]));
        tris.extend(quad_y(200.0, 200.0, [0.0, 1.0, 0.0]));
        let sm = ShadowMap::build(&tris).expect("应生成阴影图");
        // 遮挡板正下方的地面点 → 被挡（3×3 PCF 全黑）
        let under = sm.sample([0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.0);
        assert!(under < 0.05, "遮挡板正下方应被阴影覆盖，实际 {under}");
        // 遮挡板外侧的地面点 → 受光
        let outside = sm.sample([350.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.0);
        assert!(outside > 0.99, "遮挡板外侧应受光，实际 {outside}");
        // 遮挡板自身顶面 → 不能被自己挡住（bias 生效）
        let top = sm.sample([0.0, 200.0, 0.0], [0.0, 1.0, 0.0], 0.0);
        assert!(top > 0.95, "遮挡板顶面不应自阴影，实际 {top}");
        // 去掉遮挡板后正下方恢复受光
        let floor_only = ShadowMap::build(&quad_y(0.0, 800.0, [0.0, 1.0, 0.0]));
        let lit = floor_only.expect("仅地面").sample([0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.0);
        assert!(lit > 0.99, "没有遮挡物时应全亮，实际 {lit}");
        assert!(ShadowMap::build(&[]).is_none());
    }

    #[test]
    fn s84_shadows_toggle_changes_real_scene_pixels() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        let mut cam = k.cam;
        cam.dist = 18_000.0;
        r.settings.shadows = false;
        let (off, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        r.settings.shadows = true;
        r.settings.shadow_strength = 1.0;
        let (on, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        let mut changed = 0usize;
        let mut sum_off = 0u64;
        let mut sum_on = 0u64;
        for (a, b) in off.chunks_exact(4).zip(on.chunks_exact(4)) {
            if a[3] == 0 && b[3] == 0 {
                continue;
            }
            let da = a[0] as i32 + a[1] as i32 + a[2] as i32;
            let db = b[0] as i32 + b[1] as i32 + b[2] as i32;
            if (da - db).abs() > 8 {
                changed += 1;
            }
            sum_off += da.max(0) as u64;
            sum_on += db.max(0) as u64;
        }
        assert!(changed > 50, "开关阴影后应有明显像素变化，实际 {changed}");
        assert!(sum_on < sum_off, "阴影应整体压暗场景：{sum_off} -> {sum_on}");
    }

    #[test]
    fn s85_ssao_flat_plane_is_clean_and_near_occluder_darkens() {
        let (w, h) = (48u32, 32u32);
        let n = (w * h) as usize;
        let plane = 1.0f32 / 1000.0;
        let mut depth = vec![plane; n];
        let mut normals = vec![0.0f32; n * 3];
        for i in 0..n {
            normals[i * 3 + 2] = -1.0; // 面向相机（视空间 -z）
        }
        let ao_w = vec![1.0f32; n];
        // 1) 纯平面：半球采样都落在同一深度，不应产生任何遮蔽
        let mut hdr = vec![1.0f32; n * 3];
        apply_ssao(&mut hdr, &depth, &normals, &ao_w, w, h, 0.8);
        let min_flat = hdr.iter().cloned().fold(f32::INFINITY, f32::min);
        let max_flat = hdr.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!(min_flat > 0.995 && max_flat < 1.005, "平面不应被 SSAO 涂黑：{min_flat}..{max_flat}");
        // 2) 中间竖条更靠近相机（z=900mm，比平面近 100mm）→ 两侧贴边处被遮蔽
        for y in 0..h as usize {
            for x in 24..28 {
                depth[y * w as usize + x] = 1.0 / 900.0;
            }
        }
        let mut hdr = vec![1.0f32; n * 3];
        apply_ssao(&mut hdr, &depth, &normals, &ao_w, w, h, 0.8);
        let row = 16usize;
        let near = (row * w as usize + 22) * 3; // 竖条左侧 2px
        let far = (row * w as usize + 3) * 3; // 远离竖条
        assert!(hdr[near] < 0.95, "靠近凸起处应被暗化，实际 {}", hdr[near]);
        assert!(hdr[far] > 0.995, "远离遮挡处应保持受光，实际 {}", hdr[far]);
        // 3) 全自发光权重 0：SSAO 不得暗化任何像素
        let zero_w = vec![0.0f32; n];
        let mut hdr = vec![1.0f32; n * 3];
        apply_ssao(&mut hdr, &depth, &normals, &zero_w, w, h, 0.8);
        assert!(hdr.iter().all(|v| (*v - 1.0).abs() < 1e-5), "自发光像素不应被 SSAO 暗化");
        // 4) 强度 0：等价于关闭
        let mut hdr = vec![1.0f32; n * 3];
        apply_ssao(&mut hdr, &depth, &normals, &ao_w, w, h, 0.0);
        assert!(hdr.iter().all(|v| (*v - 1.0).abs() < 1e-5));
    }

    #[test]
    fn s85_ssao_toggle_changes_real_scene_pixels_but_keeps_emissive_crystals() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        let mut cam = k.cam;
        cam.dist = 18_000.0;
        // 关掉阴影 / 后处理，单独看 SSAO：干净基线 vs 开 SSAO
        r.settings = crate::render3d::RenderSettings::preset(3);
        r.settings.shadows = false;
        r.settings.ssao = false;
        let (off, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        r.settings.ssao = true;
        r.settings.ssao_strength = 0.8;
        let (on, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        let mut changed = 0usize;
        let mut sum_off = 0u64;
        let mut sum_on = 0u64;
        let mut cyan_off = 0usize;
        let mut cyan_on = 0usize;
        for (a, b) in off.chunks_exact(4).zip(on.chunks_exact(4)) {
            if a[3] == 0 && b[3] == 0 {
                continue;
            }
            let da = a[0] as i32 + a[1] as i32 + a[2] as i32;
            let db = b[0] as i32 + b[1] as i32 + b[2] as i32;
            if (da - db).abs() > 6 {
                changed += 1;
            }
            sum_off += da.max(0) as u64;
            sum_on += db.max(0) as u64;
            if a[2] > 180 && a[1] > 150 && a[0] < 190 {
                cyan_off += 1;
            }
            if b[2] > 180 && b[1] > 150 && b[0] < 190 {
                cyan_on += 1;
            }
        }
        assert!(changed > 30, "开关 SSAO 后应有明显像素变化，实际 {changed}");
        assert!(sum_on < sum_off, "SSAO 应整体压暗非自发光像素：{sum_off} -> {sum_on}");
        assert!(
            cyan_on + 3 >= cyan_off,
            "自发光亮青色水晶像素不应被 SSAO 明显吃掉：{cyan_off} -> {cyan_on}"
        );
    }

    #[test]
    fn s86_pcss_softens_penumbra_while_contact_stays_dark() {
        // 地面 ±1200mm（y=0）+ 悬空遮挡板 y=500（±150mm）。
        let mut tris = Vec::new();
        tris.extend(quad_y(0.0, 1200.0, [0.0, 1.0, 0.0]));
        tris.extend(quad_y(500.0, 150.0, [0.0, 1.0, 0.0]));
        let sm = ShadowMap::build(&tris).expect("应生成阴影图");
        // 遮挡板中心沿 -KEY_DIR 投到地面的阴影中心。
        let ld = {
            let l = (KEY_DIR[0] * KEY_DIR[0] + KEY_DIR[1] * KEY_DIR[1] + KEY_DIR[2] * KEY_DIR[2]).sqrt();
            [KEY_DIR[0] / l, KEY_DIR[1] / l, KEY_DIR[2] / l]
        };
        let t = 500.0 / ld[1];
        let cx = -ld[0] * t;
        let cz = -ld[2] * t;
        // 1) 正下方：PCSS 仍然接近全黑
        let under = sm.sample([cx, 0.0, cz], [0.0, 1.0, 0.0], 0.9);
        assert!(under < 0.1, "遮挡板正下方 PCSS 应仍为阴影，实际 {under}");
        // 2) 远处：无遮挡物 → 全亮
        let far = sm.sample([cx + 700.0, 0.0, cz], [0.0, 1.0, 0.0], 0.9);
        assert!(far > 0.99, "远离遮挡物应受光，实际 {far}");
        // 3) 扫过阴影右边缘：PCSS（0.9）的半影过渡点数明显多于硬 3×3 PCF（0.0）
        let mut hard_partial = 0usize;
        let mut soft_partial = 0usize;
        let mut max_diff = 0.0f32;
        for i in 0..32 {
            let x = cx + 128.0 + i as f32 * 4.0;
            let h = sm.sample([x, 0.0, cz], [0.0, 1.0, 0.0], 0.0);
            let sft = sm.sample([x, 0.0, cz], [0.0, 1.0, 0.0], 0.9);
            if h > 0.05 && h < 0.95 {
                hard_partial += 1;
            }
            if sft > 0.05 && sft < 0.95 {
                soft_partial += 1;
            }
            max_diff = max_diff.max((h - sft).abs());
        }
        assert!(
            soft_partial >= hard_partial + 2,
            "PCSS 半影应比固定 3×3 PCF 更宽：hard={hard_partial}, soft={soft_partial}"
        );
        assert!(max_diff > 0.1, "软硬阴影在边缘应有明显差异，实际 {max_diff}");
    }

    #[test]
    fn s86_pcss_softness_changes_real_scene_pixels() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        let mut cam = k.cam;
        cam.dist = 18_000.0;
        r.settings = crate::render3d::RenderSettings::preset(3);
        r.settings.ssao = false;
        r.settings.shadows = true;
        r.settings.shadow_strength = 1.0;
        r.settings.shadow_softness = 0.0;
        let (hard, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        r.settings.shadow_softness = 0.9;
        let (soft, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        let mut changed = 0usize;
        let mut max_diff = 0i32;
        let mut sum_hard = 0u64;
        let mut sum_soft = 0u64;
        for (a, b) in hard.chunks_exact(4).zip(soft.chunks_exact(4)) {
            if a[3] == 0 && b[3] == 0 {
                continue;
            }
            let da = a[0] as i32 + a[1] as i32 + a[2] as i32;
            let db = b[0] as i32 + b[1] as i32 + b[2] as i32;
            let diff = (da - db).abs();
            max_diff = max_diff.max(diff);
            if diff > 6 {
                changed += 1;
            }
            sum_hard += da.max(0) as u64;
            sum_soft += db.max(0) as u64;
        }
        assert!(changed > 20, "开关 PCSS 软阴影后应有像素变化，实际 {changed}");
        assert!(max_diff > 20, "软硬阴影边缘应有可见差异，实际 {max_diff}");
        // 半影把阴影边缘的亮面透出来，整体不应变暗
        assert!(sum_soft >= sum_hard.saturating_sub(sum_hard / 100));
    }

    #[test]
    fn s87_env_ibl_gradient_and_sun_lobe() {
        // 天顶偏蓝、地面反弹更暗；地平线偏暖。
        let sky = env_irradiance([0.0, 1.0, 0.0]);
        let ground = env_irradiance([0.0, -1.0, 0.0]);
        let horizon = env_irradiance([0.0, 0.0, 0.0]);
        assert!(sky[2] > ground[2] + 0.15, "天顶应比地面更蓝：{sky:?} vs {ground:?}");
        assert!(horizon[0] > sky[0] * 1.4, "地平应比天顶偏暖：{horizon:?} vs {sky:?}");
        assert!(sky[1] > ground[1] && sky[0] > ground[0]);
        // 太阳光斑：反射方向对准主光时明显更亮，光滑表面比粗糙表面更集中。
        let l = (KEY_DIR[0] * KEY_DIR[0] + KEY_DIR[1] * KEY_DIR[1] + KEY_DIR[2] * KEY_DIR[2]).sqrt();
        let ld = [KEY_DIR[0] / l, KEY_DIR[1] / l, KEY_DIR[2] / l];
        let toward = env_specular(ld, 0.15);
        let away = env_specular([-ld[0], -ld[1], -ld[2]], 0.15);
        assert!(toward[0] > away[0] + 0.7, "对准太阳的反射应有明显光斑：{toward:?} vs {away:?}");
        let toward_rough = env_specular(ld, 0.95);
        assert!(
            toward[0] - toward_rough[0] > 0.5,
            "光滑表面太阳光斑应比粗糙表面更集中：{toward:?} vs {toward_rough:?}"
        );
    }

    #[test]
    fn s87_ibl_toggle_changes_real_scene_pixels() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        let mut cam = k.cam;
        cam.dist = 18_000.0;
        r.settings = crate::render3d::RenderSettings::preset(3);
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ibl = false;
        let (off, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        r.settings.ibl = true;
        r.settings.ibl_strength = 1.0;
        let (on, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        let mut changed = 0usize;
        let mut sum_off = 0u64;
        let mut sum_on = 0u64;
        let mut cyan_off = 0usize;
        let mut cyan_on = 0usize;
        for (a, b) in off.chunks_exact(4).zip(on.chunks_exact(4)) {
            if a[3] == 0 && b[3] == 0 {
                continue;
            }
            let da = a[0] as i32 + a[1] as i32 + a[2] as i32;
            let db = b[0] as i32 + b[1] as i32 + b[2] as i32;
            if (da - db).abs() > 6 {
                changed += 1;
            }
            sum_off += da.max(0) as u64;
            sum_on += db.max(0) as u64;
            if a[2] > 180 && a[1] > 150 && a[0] < 190 {
                cyan_off += 1;
            }
            if b[2] > 180 && b[1] > 150 && b[0] < 190 {
                cyan_on += 1;
            }
        }
        assert!(changed > 50, "开关 IBL 后应有明显像素变化，实际 {changed}");
        assert!(sum_on > sum_off, "IBL 环境光应整体提亮 / 染色场景：{sum_off} -> {sum_on}");
        assert!(
            cyan_on + 3 >= cyan_off,
            "亮青水晶像素不应被 IBL 吃掉：{cyan_off} -> {cyan_on}"
        );
    }

    #[test]
    fn s88_hdr_rgbe_parses_flat_and_new_rle_rows() {
        // 4×1 未压缩 RGBE（宽 < 8，不走新式 RLE）：纯红 1.0 → (64,0,0,130)
        let mut flat = Vec::new();
        flat.extend_from_slice(b"#?RADIANCE\n# test\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 4\n");
        for _ in 0..4 {
            flat.extend_from_slice(&[64, 0, 0, 130]);
        }
        let (w, h, px) = parse_hdr_rgbe(&flat).expect("未压缩行应能解析");
        assert_eq!((w, h), (4, 1));
        assert!((px[0][0] - 1.0).abs() < 0.02, "纯红应解出 1.0：{:?}", px[0]);
        assert_eq!((px[0][1], px[0][2]), (0.0, 0.0));

        // 8×2 新式 RLE：第 0 行全 [64,64,64,130]（= 1.0），第 1 行全 0（黑）。
        let mut rle = Vec::new();
        rle.extend_from_slice(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 8\n");
        for row in 0..2 {
            rle.extend_from_slice(&[2, 2, 0, 8]);
            for ch in 0..4 {
                let v = if row == 0 {
                    if ch == 3 {
                        130
                    } else {
                        64
                    }
                } else {
                    0
                };
                rle.extend_from_slice(&[128 + 8, v]);
            }
        }
        let (w, h, px) = parse_hdr_rgbe(&rle).expect("新式 RLE 应能解析");
        assert_eq!((w, h), (8, 2));
        assert!((px[0][0] - 1.0).abs() < 0.02, "游程解码应为 1.0：{:?}", px[0]);
        assert!((px[7][1] - 1.0).abs() < 0.02);
        assert_eq!(px[8], [0.0, 0.0, 0.0], "第二行应为黑");

        // 截断 / 非 HDR / 格式不对都要报错（不能 panic）。
        assert!(parse_hdr_rgbe(&rle[..rle.len() - 3]).is_err());
        assert!(parse_hdr_rgbe(b"not a hdr").is_err());
        assert!(parse_hdr_rgbe(
            b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 2\n\x01\x02"
        )
        .is_err());
    }

    #[test]
    fn s88_envmap_irradiance_and_specular_from_synthetic_sky() {
        // 64×32 合成天空：上半蓝 [0.08,0.16,0.65]，下半暗褐；+Z 上方放一颗太阳亮点。
        let (w, h) = (64usize, 32usize);
        let mut px = vec![[0.0f32; 3]; w * h];
        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            let dir = env_uv_to_dir(0.5, v);
            for x in 0..w {
                px[y * w + x] = if dir[1] >= 0.0 {
                    [0.08, 0.16, 0.65]
                } else {
                    [0.03, 0.025, 0.02]
                };
            }
        }
        let sun_dir = {
            let l = (0.15f32 * 0.15 + 0.35 * 0.35 + 0.92 * 0.92).sqrt();
            [0.15 / l, 0.35 / l, 0.92 / l]
        };
        let (su, sv) = env_dir_to_uv(sun_dir);
        let sx = (su * w as f32).floor() as usize % w;
        let sy = (sv * h as f32).floor() as usize % h;
        px[sy * w + sx] = [12.0, 10.0, 6.0];
        let env = EnvMap::from_rgb(w, h, px);

        // 方向 ↔ UV 互逆
        let (u, v) = env_dir_to_uv([0.15, 0.35, 0.92]);
        let d2 = env_uv_to_dir(u, v);
        let l = (d2[0] * d2[0] + d2[1] * d2[1] + d2[2] * d2[2]).sqrt();
        assert!(
            (d2[0] / l - sun_dir[0]).abs() < 0.01 && (d2[1] / l - sun_dir[1]).abs() < 0.01,
            "方向 ↔ UV 应互逆（快速三角近似误差内）：{d2:?} vs {sun_dir:?}"
        );

        // 辐照度：朝上应是蓝天色，朝下是暗地面
        let up = env.irradiance([0.0, 1.0, 0.0]);
        let down = env.irradiance([0.0, -1.0, 0.0]);
        assert!(up[2] > up[0] * 3.0, "朝天应偏蓝：{up:?}");
        assert!(up[2] > down[2] * 4.0, "朝天应比朝地亮：{up:?} vs {down:?}");

        // 基图采样：太阳方向明显亮于反向
        let s_hi = env.sample_dir(sun_dir);
        let s_lo = env.sample_dir([-sun_dir[0], -sun_dir[1], -sun_dir[2]]);
        assert!(s_hi[0] > s_lo[0] * 4.0, "太阳方向应更亮：{s_hi:?} vs {s_lo:?}");

        // 预滤波高光：光滑 0.05 在太阳方向远强于粗糙 0.95
        let sharp = env.specular(sun_dir, 0.05);
        let blur = env.specular(sun_dir, 0.95);
        assert!(
            sharp[0] > blur[0] + 1.0,
            "光滑表面太阳高光应更集中：{sharp:?} vs {blur:?}"
        );
    }

    #[test]
    fn s88_golden_hour_hdr_loads_and_builds_env() {
        let p = assets_dir().join("hdri/golden_hour.hdr");
        let env = EnvMap::load(&p).expect("示例 HDRI 应能加载");
        assert_eq!(env.dims(), (1024, 512));
        assert!(env.peak > 4.0, "示例 HDRI 应含太阳高光，峰值 {}", env.peak);
        // 天顶（+Y）偏冷蓝
        let top = env.sample_dir([0.0, 0.98, 0.2]);
        assert!(top[2] > top[0] * 1.8, "天顶应偏蓝：{top:?}");
        // 太阳方位（方位角 48°、仰角 7.5°）有强太阳光斑
        let az = 48f32.to_radians();
        let el = 7.5f32.to_radians();
        let sun_dir = [el.cos() * az.sin(), el.sin(), el.cos() * az.cos()];
        let sun = env.sample_dir(sun_dir);
        assert!(sun[0] > 5.0, "太阳方位应有强光斑：{sun:?}");
        // 太阳侧地平线比反侧更暖、更亮
        let el_h = 2.0f32.to_radians();
        let warm_h = env.sample_dir([el_h.cos() * az.sin(), el_h.sin(), el_h.cos() * az.cos()]);
        let cool_h = env.sample_dir([
            el_h.cos() * (-az).sin(),
            el_h.sin(),
            el_h.cos() * (-az).cos(),
        ]);
        assert!(
            warm_h[0] > cool_h[0] * 1.5 && warm_h[0] > warm_h[2],
            "太阳侧地平线应更暖更亮：{warm_h:?} vs {cool_h:?}"
        );
        // 辐照度：天空半球比地面半球亮得多
        let up = env.irradiance([0.0, 1.0, 0.0]);
        let down = env.irradiance([0.0, -1.0, 0.0]);
        assert!(up[1] > down[1] * 2.0, "天空辐照应比地面亮：{up:?} vs {down:?}");
    }

    #[test]
    fn s88_hdri_drives_sky_background_and_scene_lighting() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        let mut cam = k.cam;
        cam.dist = 18_000.0;
        r.settings = RenderSettings::preset(3);
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ibl = true;
        r.settings.ibl_strength = 1.0;

        // 程序化天空：背景透明（alpha 0）
        let (proc_px, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        let corner = ((4 * 320 + 4) * 4) as usize;
        assert_eq!(proc_px[corner + 3], 0, "程序化天空 + 透明背景时左上角应透明");

        // 加载示例 HDRI：背景变成 HDRI 天空（不透明），几何受光也变
        let msg = r.load_hdri("hdri/golden_hour.hdr").expect("加载示例 HDRI");
        assert!(msg.contains("1024×512"), "状态文案应含尺寸：{msg}");
        r.settings.hdri = "hdri/golden_hour.hdr".to_string();
        let (hdri_px, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        assert_eq!(hdri_px[corner + 3], 255, "HDRI 天空背景应不透明");
        // 天空上沿（高仰角，偏冷蓝）比地平线附近（暖橙）更暗
        let px_at = |x: usize, y: usize| -> [u8; 4] {
            let o = (y * 320 + x) * 4;
            [hdri_px[o], hdri_px[o + 1], hdri_px[o + 2], hdri_px[o + 3]]
        };
        let top = px_at(4, 4);
        let horiz = px_at(4, 46);
        let sum_top: i32 = top[..3].iter().map(|v| *v as i32).sum();
        let sum_horiz: i32 = horiz[..3].iter().map(|v| *v as i32).sum();
        assert!(
            sum_horiz > sum_top + 15,
            "地平线暖橙应比上沿天顶亮：top={top:?}({sum_top}) horiz={horiz:?}({sum_horiz})"
        );
        // 几何像素（程序化渲染下 alpha=255 的像素）在 HDRI 下受光 / 反射明显不同
        let mut changed = 0usize;
        for (a, b) in proc_px.chunks_exact(4).zip(hdri_px.chunks_exact(4)) {
            if a[3] != 255 {
                continue;
            }
            let da = a[0] as i32 + a[1] as i32 + a[2] as i32;
            let db = b[0] as i32 + b[1] as i32 + b[2] as i32;
            if (da - db).abs() > 8 {
                changed += 1;
            }
        }
        assert!(changed > 200, "HDRI 应改变场景受光，实际变化像素 {changed}");

        // 加载失败要报错且不残留旧环境；清空回到程序化天空
        assert!(r.load_hdri("hdri/不存在.hdr").is_err());
        assert!(r.hdri_status.contains("加载失败"), "{}", r.hdri_status);
        let _ = r.load_hdri("");
        assert!(r.hdri_status.contains("未加载"), "{}", r.hdri_status);
    }

    #[test]
    fn s89_ssr_blends_screen_space_reflection_into_glossy_pixels() {
        // 合成视空间缓冲：48×48，平面在 z=1000 且法线向左倾斜（反射朝屏幕左前方），
        // 左侧 4..12 列放一个更近（z=700）的高亮块；镜面反射应把亮块颜色混进中间偏右的平面像素。
        let (w, h) = (48usize, 48usize);
        let n = w * h;
        let mut hdr = vec![0.0f32; n * 3];
        let mut depth = vec![0.0f32; n];
        let mut normals = vec![0.0f32; n * 3];
        let mut gloss = vec![1.0f32; n * 2];
        let nl = (0.45f32 * 0.45 + 0.89 * 0.89).sqrt();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let block = (4..12).contains(&x);
                depth[i] = if block { 1.0 / 700.0 } else { 1.0 / 1000.0 };
                let c = if block { [8.0, 6.0, 3.0] } else { [0.2, 0.2, 0.2] };
                hdr[i * 3] = c[0];
                hdr[i * 3 + 1] = c[1];
                hdr[i * 3 + 2] = c[2];
                normals[i * 3] = -0.45 / nl;
                normals[i * 3 + 2] = -0.89 / nl;
                gloss[i * 2] = 0.12;
                gloss[i * 2 + 1] = 0.25;
            }
        }
        // 强度 0：完全不改
        let mut hdr0 = hdr.clone();
        apply_ssr(&mut hdr0, &depth, &normals, &gloss, 48, 48, 0.0);
        assert_eq!(hdr0, hdr, "SSR 强度 0 不应改动 HDR");
        // 粗糙度 1.0：全不参与
        let mut rough = gloss.clone();
        for c in rough.chunks_exact_mut(2) {
            c[0] = 1.0;
        }
        let mut hdr_rough = hdr.clone();
        apply_ssr(&mut hdr_rough, &depth, &normals, &rough, 48, 48, 1.0);
        assert_eq!(hdr_rough, hdr, "粗糙度 1.0 不应有屏幕空间反射");
        // 正常强度：应有一批像素被替换成亮块颜色（亮度明显上升），亮块自身不变
        let mut hdr1 = hdr.clone();
        apply_ssr(&mut hdr1, &depth, &normals, &gloss, 48, 48, 1.0);
        let mut changed = 0usize;
        let mut brighter = 0usize;
        for i in 0..n {
            let o = i * 3;
            let before = hdr[o] + hdr[o + 1] + hdr[o + 2];
            let after = hdr1[o] + hdr1[o + 1] + hdr1[o + 2];
            if (after - before).abs() > 0.05 {
                changed += 1;
                let x = i % w;
                if after > before && (12..w).contains(&x) {
                    brighter += 1;
                }
            }
        }
        assert!(
            changed > 20 && brighter > 20,
            "SSR 应把左侧亮块反射进光滑平面（changed={changed}, brighter={brighter}）"
        );
        // 亮块本身（x 4..12）不应被反射改写（法线倾斜使其反射大多朝下 / 朝外）
        let mut block_changed = 0usize;
        for y in 0..h {
            for x in 4..12 {
                let i = y * w + x;
                let o = i * 3;
                if (hdr1[o] - hdr[o]).abs() > 0.05 {
                    block_changed += 1;
                }
            }
        }
        assert_eq!(block_changed, 0, "亮块自身应保持不变");
    }

    #[test]
    fn s89_ssr_changes_real_scene_glossy_surfaces() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        let mut cam = k.cam;
        cam.dist = 18_000.0;
        // 干净预设基础：关掉阴影 / SSAO / IBL 以外的干扰，只比较 SSR 开关差异
        r.settings = RenderSettings::preset(3);
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ibl = false;
        r.settings.ssr = false;
        let (off, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        r.settings.ssr = true;
        r.settings.ssr_strength = 1.0;
        let (on, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        let mut changed = 0usize;
        let mut total_diff = 0i64;
        for (a, b) in off.chunks_exact(4).zip(on.chunks_exact(4)) {
            if a[3] != 255 {
                continue;
            }
            let d = (a[0] as i32 - b[0] as i32).abs()
                + (a[1] as i32 - b[1] as i32).abs()
                + (a[2] as i32 - b[2] as i32).abs();
            if d > 4 {
                changed += 1;
                total_diff += d as i64;
            }
        }
        assert!(
            changed > 10,
            "真实场景光滑水晶应被 SSR 反射改写（changed={changed}, diff={total_diff}）"
        );
    }

    #[test]
    fn s89_hdri_rotation_aligns_sun_and_exposure_scales_env() {
        // env_rotate_dir：环境绕 +Y 旋转 θ 后，世界方向 R_y(θ)·s 采样到原环境方向 s
        let s = [0.35f32, 0.30, 0.89];
        let (sn, cs) = 140f32.to_radians().sin_cos();
        let world = [s[0] * cs + s[2] * sn, s[1], -s[0] * sn + s[2] * cs];
        let local = env_rotate_dir(world, 140.0);
        assert!(
            (local[0] - s[0]).abs() < 1e-4
                && (local[1] - s[1]).abs() < 1e-4
                && (local[2] - s[2]).abs() < 1e-4,
            "旋转后采样坐标应还原：{local:?} vs {s:?}"
        );
        assert_eq!(env_rotate_dir(s, 0.0), s);

        // 真实场景：加载 golden_hour 后旋转 140° 天空太阳 / 受光显著变化；亮度 0.35 整体压暗
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        let mut cam = k.cam;
        cam.dist = 18_000.0;
        r.settings = RenderSettings::preset(3);
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ssr = false;
        r.settings.ibl = true;
        r.settings.ibl_strength = 1.0;
        let _ = r.load_hdri("hdri/golden_hour.hdr").expect("加载示例 HDRI");
        r.settings.hdri = "hdri/golden_hour.hdr".to_string();
        let (base, _) = r.render_pixels(k.doc.scene(), &cam, 240, 160);
        r.settings.hdri_rot = 140.0;
        let (rot, _) = r.render_pixels(k.doc.scene(), &cam, 240, 160);
        let mut changed = 0usize;
        for (a, b) in base.chunks_exact(4).zip(rot.chunks_exact(4)) {
            let d = (a[0] as i32 - b[0] as i32).abs()
                + (a[1] as i32 - b[1] as i32).abs()
                + (a[2] as i32 - b[2] as i32).abs();
            if d > 12 {
                changed += 1;
            }
        }
        assert!(
            changed > 3000,
            "旋转 HDRI 140° 应显著改变天空与受光（changed={changed}）"
        );
        // 亮度 0.35：天空上沿（纯 HDRI 背景）明显压暗，整幅平均亮度也下降
        r.settings.hdri_rot = 0.0;
        r.settings.hdri_exposure = 0.35;
        let (dim, _) = r.render_pixels(k.doc.scene(), &cam, 240, 160);
        let lum = |px: &[u8]| -> i64 {
            px.chunks_exact(4)
                .filter(|p| p[3] == 255)
                .map(|p| p[0] as i64 + p[1] as i64 + p[2] as i64)
                .sum()
        };
        let top = |px: &[u8]| -> i64 {
            px[..240 * 14 * 4]
                .chunks_exact(4)
                .map(|p| p[0] as i64 + p[1] as i64 + p[2] as i64)
                .sum()
        };
        let (lb, ld) = (lum(&base), lum(&dim));
        let (tb, td) = (top(&base), top(&dim));
        assert!(
            td * 10 < tb * 8,
            "HDRI 亮度 0.35 应把天空上沿明显压暗（base={tb}, dim={td}）"
        );
        assert!(
            ld * 10 < lb * 9,
            "HDRI 亮度 0.35 应让整体画面变暗（base={lb}, dim={ld}）"
        );
    }

    #[test]
    fn s90_fog_blends_distance_height_density_and_sun_scatter() {
        // 合成 32×24 缓冲：左侧近处几何（z=1m）、右侧远处几何（z=60m）、其余天空（depth=0）。
        let (w, h) = (32u32, 24u32);
        let n = (w * h) as usize;
        let mut hdr = vec![0.0f32; n * 3];
        let mut depth = vec![0.0f32; n];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = y * w as usize + x;
                if (2..8).contains(&x) && (8..16).contains(&y) {
                    depth[i] = 1.0 / 1000.0; // 1 m
                    hdr[i * 3] = 0.8;
                    hdr[i * 3 + 1] = 0.8;
                    hdr[i * 3 + 2] = 0.8;
                } else if (20..28).contains(&x) && (8..16).contains(&y) {
                    depth[i] = 1.0 / 60_000.0; // 60 m
                    hdr[i * 3] = 0.8;
                    hdr[i * 3 + 1] = 0.8;
                    hdr[i * 3 + 2] = 0.8;
                } else {
                    hdr[i * 3] = 0.2; // 天空：不应被雾改动
                    hdr[i * 3 + 1] = 0.1;
                    hdr[i * 3 + 2] = 0.05;
                }
            }
        }
        let base = hdr.clone();
        let mut rs = RenderSettings::default();
        rs.bg = 1;
        rs.fog = true;
        rs.fog_density = 1.0;
        rs.fog_falloff = 0.0;
        rs.fog_sun = 0.0;
        let eye_low = [0.0f32, 0.0, 0.0];
        let r = [1.0f32, 0.0, 0.0];
        let u = [0.0f32, 1.0, 0.0];
        let f = [0.0f32, 0.0, 1.0];
        let near = (12 * w as usize + 5) * 3;
        let far = (12 * w as usize + 24) * 3;
        let sky = 0usize;
        // 1) 均匀距离雾（眼睛贴地，height 分量 = 全密度）：近处几乎不变、远处明显变暗、天空不变
        let mut a = hdr.clone();
        apply_atmosphere_fog(&mut a, &depth, w, h, &rs, eye_low, r, u, f, None);
        assert_eq!(&a[sky * 3..sky * 3 + 3], &base[sky * 3..sky * 3 + 3], "天空像素不应被雾改动");
        assert!(a[near] > 0.75, "1 m 近处雾量应很小（r={}）", a[near]);
        assert!(a[far] < 0.55, "60 m 远处应被雾明显拉向暮色地平（r={}）", a[far]);
        assert!(a[far] < a[near] - 0.15, "越远雾越浓");
        // 2) 密度越大 → 远处越靠向雾色
        let mut rs_thin = rs.clone();
        rs_thin.fog_density = 0.2;
        let mut thin = hdr.clone();
        apply_atmosphere_fog(&mut thin, &depth, w, h, &rs_thin, eye_low, r, u, f, None);
        assert!(thin[far] > a[far] + 0.1, "低密度雾应更轻（thin={}, dense={}）", thin[far], a[far]);
        // 3) 高度衰减：相机在 30 m 高空平视 → 贴地指数高度雾几乎为零（falloff=1 比 falloff=0 轻得多）
        let eye_high = [0.0f32, 30_000.0, 0.0];
        let mut rs_hi = rs.clone();
        rs_hi.fog_falloff = 1.0;
        let mut alt = hdr.clone();
        apply_atmosphere_fog(&mut alt, &depth, w, h, &rs_hi, eye_high, r, u, f, None);
        assert!(alt[far] > 0.7, "30 m 高空只有高度雾时应几乎无雾（r={}）", alt[far]);
        let mut rs_lo = rs.clone();
        rs_lo.fog_falloff = 0.0;
        let mut alt0 = hdr.clone();
        apply_atmosphere_fog(&mut alt0, &depth, w, h, &rs_lo, eye_high, r, u, f, None);
        assert!(alt0[far] < 0.55, "falloff=0 时高空同样有距离雾");
        // 4) 太阳前向散射：视线正对主光时远处雾色被明显提亮
        let ld = {
            let l = (KEY_DIR[0] * KEY_DIR[0] + KEY_DIR[1] * KEY_DIR[1] + KEY_DIR[2] * KEY_DIR[2]).sqrt();
            [KEY_DIR[0] / l, KEY_DIR[1] / l, KEY_DIR[2] / l]
        };
        let r_sun = {
            let c = [ld[2], 0.0, -ld[0]]; // up × fwd
            let l = (c[0] * c[0] + c[2] * c[2]).sqrt().max(1e-6);
            [c[0] / l, 0.0, c[2] / l]
        };
        let u_sun = [
            ld[1] * r_sun[2] - ld[2] * r_sun[1],
            ld[2] * r_sun[0] - ld[0] * r_sun[2],
            ld[0] * r_sun[1] - ld[1] * r_sun[0],
        ];
        let mut rs_sun = rs.clone();
        rs_sun.fog_sun = 1.0;
        let mut sun = hdr.clone();
        apply_atmosphere_fog(&mut sun, &depth, w, h, &rs_sun, eye_low, r_sun, u_sun, ld, None);
        assert!(
            sun[far] > a[far] + 0.15,
            "正对主光时远处雾应被前向散射提亮（sun={}, nosun={}）",
            sun[far],
            a[far]
        );
    }

    #[test]
    fn s90_fog_hazes_real_scene_geometry_not_sky() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        let cam = k.cam;
        r.settings = RenderSettings::preset(3); // bg 0 透明，方便区分几何（alpha 255）与天空（alpha 0）
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ibl = false;
        r.settings.ssr = false;
        r.settings.fog = false;
        let (off, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        r.settings.fog = true;
        r.settings.fog_density = 1.1;
        r.settings.fog_falloff = 0.5;
        r.settings.fog_sun = 0.5;
        let (on, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        let mut geo_changed = 0usize;
        let mut sky_changed = 0usize;
        let mut sum_diff = 0i64;
        for (a, b) in off.chunks_exact(4).zip(on.chunks_exact(4)) {
            let d = (a[0] as i32 - b[0] as i32).abs()
                + (a[1] as i32 - b[1] as i32).abs()
                + (a[2] as i32 - b[2] as i32).abs();
            if a[3] == 255 {
                if d > 4 {
                    geo_changed += 1;
                    sum_diff += d as i64;
                }
            } else if d > 0 {
                sky_changed += 1;
            }
        }
        assert_eq!(sky_changed, 0, "透明天空像素不应被雾改动");
        assert!(
            geo_changed > 3000,
            "真实场景几何应被大气雾大范围改写（changed={geo_changed}, diff={sum_diff}）"
        );
    }

    #[test]
    fn s91_probe_captures_scene_environment_and_changes_ibl_shading() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        let cam = k.cam;
        // 干净预设 + 关 IBL / 阴影 / SSAO / SSR / 雾：着色只有三光源 → 开探针后 IBL 来自场景捕获
        r.settings = RenderSettings::preset(3);
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ibl = false;
        r.settings.ssr = false;
        r.settings.fog = false;
        r.settings.probe = false;
        let (off, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        // 开探针但还没 sync：不崩、画面与关探针一致（回退到原环境）
        r.settings.probe = true;
        let (stale, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        assert_eq!(off, stale, "未捕获时开探针应回退原着色");
        r.sync_probe(k.doc.scene());
        assert!(r.probe_status.starts_with("已捕获 64×32"), "{}", r.probe_status);
        {
            let env = r.probe_map.as_ref().expect("探针环境已建");
            assert_eq!(env.dims(), (64, 32));
            let up: f32 = env.sample_dir([0.0, 1.0, 0.0]).iter().sum();
            let down: f32 = env.sample_dir([0.0, -1.0, 0.0]).iter().sum();
            assert!((up - down).abs() > 0.01, "探针上下半球应来自场景（up={up}, down={down}）");
        }
        let (on, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        let mut changed = 0usize;
        let mut sum_diff = 0i64;
        for (a, b) in off.chunks_exact(4).zip(on.chunks_exact(4)) {
            if a[3] != 255 {
                continue;
            }
            let d = (a[0] as i32 - b[0] as i32).abs()
                + (a[1] as i32 - b[1] as i32).abs()
                + (a[2] as i32 - b[2] as i32).abs();
            if d > 4 {
                changed += 1;
                sum_diff += d as i64;
            }
        }
        assert!(
            changed > 2000,
            "探针环境驱动 IBL 应明显改写真实场景着色（changed={changed}, diff={sum_diff}）"
        );
        // 缓存：相同输入再次 sync 不重捕获（状态文案不变）
        let st1 = r.probe_status.clone();
        r.sync_probe(k.doc.scene());
        assert_eq!(r.probe_status, st1, "相同输入应复用探针缓存");
        // 移动探针位置 → 重新捕获，着色随之变化
        r.settings.probe_x = 6000.0;
        r.sync_probe(k.doc.scene());
        assert!(r.probe_status.starts_with("已捕获 64×32"));
        let (moved, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        assert_ne!(on, moved, "探针位置变化应改变捕获环境与着色");
        // 关闭探针 → 缓存清空，画面完全回到无探针
        r.settings.probe = false;
        r.sync_probe(k.doc.scene());
        assert!(r.probe_status.contains("未启用"));
        let (off2, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        assert_eq!(off, off2, "关闭探针后应完全回到无探针画面");
    }

    #[test]
    fn s92_render_scale_renders_fewer_pixels_and_updates_hud_size() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        r.settings = RenderSettings::preset(3);
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ibl = false;
        r.settings.ssr = false;
        r.settings.fog = false;
        r.settings.probe = false;
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));
        r.settings.render_scale = 1.0;
        let _ = r.paint(&ctx, rect, k.doc.scene(), &k.cam);
        assert_eq!(r.last_size, [400, 300], "1.0 缩放按原生尺寸渲染");
        assert_eq!(r.tex_size, [400, 300]);
        // 全量测试并行跑时 400×300 的墙钟只有几毫秒，时序断言会被调度抖动打成假失败
        // （实见过 full=4.0 ms / half=4.4 ms）。改成确定性校验：内部像素数按倍率平方缩、
        // 上传纹理尺寸同步，这才是渲染缩放真正要保证的契约。
        let full_px = (r.last_size[0] * r.last_size[1]) as u64;
        r.settings.render_scale = 0.5;
        let _ = r.paint(&ctx, rect, k.doc.scene(), &k.cam);
        assert_eq!(r.last_size, [200, 150], "0.5 缩放宽高各一半（HUD 尺寸同步）");
        assert_eq!(r.tex_size, [200, 150], "上传纹理也按缩放后尺寸");
        let half_px = (r.last_size[0] * r.last_size[1]) as u64;
        assert_eq!(
            half_px * 4,
            full_px,
            "0.5 缩放应只栅格化 1/4 像素（full={full_px}, half={half_px}）"
        );
        r.settings.render_scale = 0.75;
        let _ = r.paint(&ctx, rect, k.doc.scene(), &k.cam);
        assert_eq!(r.last_size, [300, 225], "0.75 缩放 = 300×225");
    }

    #[test]
    fn s93_pass_timings_break_down_real_render_stages() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let cam = k.cam;
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        r.settings = RenderSettings::preset(1); // 电影：阴影 / SSAO / SSR / 雾 / 后处理全开
        r.settings.raytrace = false; // 光追开启会替代 SSR（二者互斥）；光追阶段耗时由 s96 覆盖
        r.settings.ibl = false;
        r.settings.probe = false;
        r.settings.hdri.clear();
        let _ = r.render_pixels(k.doc.scene(), &cam, 480, 330);
        let p = r.pass_ms.get();
        for (i, name) in ["光栅", "阴影图", "SSAO", "SSR", "大气雾", "后处理", "体积光"].iter().enumerate() {
            assert!(p[i] > 0.0, "{name} 阶段应有时耗（p={p:?}）");
            assert!(p[i] < 5000.0, "{name} 阶段耗时应合理（p={p:?}）");
        }
        // 关掉阴影 / SSAO / SSR / 雾：对应阶段归 0，光栅与后处理仍有时耗
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ssr = false;
        r.settings.fog = false;
        r.settings.godrays = false;
        r.settings.raytrace = false;
        let _ = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        let q = r.pass_ms.get();
        assert!(
            q[1] < 0.05 && q[2] < 0.05 && q[3] < 0.05 && q[4] < 0.05 && q[6] < 0.05 && q[7] < 0.05,
            "关掉的阶段应≈0：{q:?}"
        );
        assert!(q[0] > 0.0 && q[5] > 0.0, "光栅与后处理始终有时耗：{q:?}");
    }

    #[test]
    fn s94_shadow_map_is_cached_across_cameras_and_rebuilt_when_scene_changes() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let cam = k.cam;
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        r.settings = RenderSettings::preset(3);
        r.settings.ssao = false;
        r.settings.ssr = false;
        r.settings.ibl = false;
        r.settings.fog = false;
        r.settings.shadows = true;
        r.settings.shadow_strength = 0.9;
        // 1) 首次渲染：阴影图需要构建并入缓存
        let (a, _) = r.render_pixels(k.doc.scene(), &cam, 320, 220);
        let first_shadow = r.pass_ms.get()[1];
        assert!(first_shadow > 0.0, "首次渲染应构建阴影图（{first_shadow} ms）");
        assert!(r.shadow_cache.borrow().is_some(), "阴影图应入缓存");
        // 2) 换相机再渲：阴影图命中缓存（≈0 ms），画面仍有内容
        let mut cam2 = cam;
        cam2.yaw += 35.0;
        cam2.dist *= 1.15;
        let (b, _) = r.render_pixels(k.doc.scene(), &cam2, 320, 220);
        let second_shadow = r.pass_ms.get()[1];
        assert!(second_shadow < 0.05, "换相机不应重建阴影图（{second_shadow} ms）");
        assert!(a.iter().any(|&v| v != 0) && b.iter().any(|&v| v != 0));
        // 3) 缓存键不匹配（模拟场景三角形变化）：应重建阴影图
        r.shadow_cache.borrow_mut().as_mut().unwrap().0 ^= 1;
        let _ = r.render_pixels(k.doc.scene(), &cam2, 320, 220);
        let rebuilt = r.pass_ms.get()[1];
        assert!(rebuilt > 0.0, "键不匹配应重建阴影图（{rebuilt} ms）");
        // 4) 缓存键对顶点位置敏感、对相同输入稳定
        let mk = |dx: f32| RTri {
            p: [[dx, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            n: [[0.0, 0.0, 1.0]; 3],
            uv: [[0.0, 0.0]; 3],
            mat: 0,
        };
        assert_ne!(shadow_cache_key(&[mk(0.0)]), shadow_cache_key(&[mk(0.5)]));
        assert_eq!(shadow_cache_key(&[mk(0.0)]), shadow_cache_key(&[mk(0.0)]));
    }

    #[test]
    fn s95_godrays_drag_bright_pixels_toward_light_source() {
        let (w, h) = (64usize, 48usize);
        let mut base = vec![0.0f32; w * h * 3];
        for y in 22..26 {
            for x in 30..34 {
                let o = (y * w + x) * 3;
                base[o] = 25.0;
                base[o + 1] = 20.0;
                base[o + 2] = 10.0;
            }
        }
        // 强度 0：完全不变
        let mut off = base.clone();
        apply_godrays(&mut off, w as u32, h as u32, 0.0);
        assert_eq!(off, base, "强度 0 不应改变 HDR");
        // 全暗：没有亮源，不生效
        let mut dark = vec![0.2f32; w * h * 3];
        let dark0 = dark.clone();
        apply_godrays(&mut dark, w as u32, h as u32, 0.6);
        assert_eq!(dark, dark0, "无 >1.0 亮像素时不应产生体积光");
        // 开体积光：靠近亮斑的像素明显变亮，远处也有微弱光束
        let mut on = base.clone();
        apply_godrays(&mut on, w as u32, h as u32, 0.6);
        let lum = |buf: &[f32], x: usize, y: usize| -> f32 {
            let o = (y * w + x) * 3;
            buf[o] + buf[o + 1] + buf[o + 2]
        };
        let near = lum(&on, 27, 24) - lum(&base, 27, 24);
        let far = lum(&on, 4, 24) - lum(&base, 4, 24);
        assert!(near > 0.5, "靠近亮斑应被光束明显提亮（near={near}）");
        assert!(near > far, "越靠近光源光束越亮（near={near}, far={far}）");
        assert!(far >= 0.0, "远处光束不应为负（far={far}）");
        // 亮源换到左侧：左像素变、右侧原位置近邻变弱
        let mut left = vec![0.0f32; w * h * 3];
        for y in 22..26 {
            for x in 6..10 {
                let o = (y * w + x) * 3;
                left[o] = 25.0;
            }
        }
        let mut on_l = left.clone();
        apply_godrays(&mut on_l, w as u32, h as u32, 0.6);
        let near_l = lum(&on_l, 12, 24) - lum(&left, 12, 24);
        let wrong_side = lum(&on_l, 24, 24) - lum(&left, 24, 24);
        assert!(near_l > 0.5, "光源在左侧时其右侧近邻应变亮（{near_l}）");
        assert!(wrong_side < near_l, "光束应朝亮源方向（{wrong_side} < {near_l}）");
        // 真实场景 + golden_hour HDRI（默认相机可见太阳）：开体积光明显改写画面，关掉后逐字节还原
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        r.settings = RenderSettings::preset(3);
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ssr = false;
        r.settings.fog = false;
        r.settings.probe = false;
        r.settings.ibl = true;
        let _ = r.load_hdri("hdri/golden_hour.hdr").expect("加载示例 HDRI");
        r.settings.hdri = "hdri/golden_hour.hdr".to_string();
        r.settings.godrays = false;
        let (a, _) = r.render_pixels(k.doc.scene(), &k.cam, 320, 220);
        r.settings.godrays = true;
        r.settings.godray_strength = 0.7;
        let (b, _) = r.render_pixels(k.doc.scene(), &k.cam, 320, 220);
        let mut changed = 0usize;
        for (x, y) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
            let d = (x[0] as i32 - y[0] as i32).abs()
                + (x[1] as i32 - y[1] as i32).abs()
                + (x[2] as i32 - y[2] as i32).abs();
            if d > 3 {
                changed += 1;
            }
        }
        assert!(changed > 1000, "真实场景 + HDRI 下体积光应明显改写画面（changed={changed}）");
        r.settings.godrays = false;
        let (c, _) = r.render_pixels(k.doc.scene(), &k.cam, 320, 220);
        assert_eq!(a, c, "关掉体积光应逐字节回到无体积光画面");
    }

    #[test]
    fn s96_cpu_bvh_traces_reflections_and_replaces_ssr() {
        let mk = |p: [[f32; 3]; 3]| RTri {
            p,
            n: [[0.0, 0.0, 1.0]; 3],
            uv: [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            mat: 0,
        };
        // 合成平面 z=0 上的直角三角形：从上方垂直射下命中 t=100
        let bvh = RtBvh::build(&[mk([[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [0.0, 100.0, 0.0]])])
            .expect("单个三角形也能建 BVH");
        let hit = bvh
            .intersect([25.0, 25.0, 100.0], [0.0, 0.0, -1.0], 0.01, 1.0e9)
            .expect("中心上方射线应命中");
        assert!((hit.t - 100.0).abs() < 1e-3, "命中距离应为 100（{}）", hit.t);
        assert!((hit.u - 0.25).abs() < 1e-3 && (hit.v - 0.25).abs() < 1e-3, "重心坐标应为 (0.25,0.25)");
        assert!(bvh
            .intersect([500.0, 25.0, 100.0], [0.0, 0.0, -1.0], 0.01, 1.0e9)
            .is_none(), "平面外射线不应命中");
        assert!(bvh
            .intersect([25.0, 25.0, 100.0], [0.0, 0.0, 1.0], 0.01, 1.0e9)
            .is_none(), "背向射线不应命中");
        // 16 个三角形：中位数划分后的 BVH 仍能命中每一个
        let mut many = Vec::new();
        for i in 0..16 {
            let x = i as f32 * 20.0;
            many.push(mk([[x, 0.0, 0.0], [x + 10.0, 0.0, 0.0], [x, 10.0, 0.0]]));
        }
        let bvh = RtBvh::build(&many).expect("多三角形 BVH");
        assert!(bvh.nodes.len() > 1, "16 个三角形应分成多节点");
        for i in 0..16 {
            let x = i as f32 * 20.0 + 2.0;
            assert!(
                bvh.intersect([x, 2.0, 50.0], [0.0, 0.0, -1.0], 0.01, 1.0e9).is_some(),
                "第 {i} 个三角形应命中"
            );
        }
        // 真实场景 + HDRI，靠近看水晶：开光追应明显改写反射像素；光追阶段入账；关掉逐字节还原
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let mut cam = k.cam;
        cam.dist = 7_000.0;
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        r.settings = RenderSettings::preset(3);
        r.settings.shadows = true;
        r.settings.ssao = false;
        r.settings.fog = false;
        r.settings.godrays = false;
        r.settings.ibl = true;
        let _ = r.load_hdri("hdri/golden_hour.hdr").expect("加载示例 HDRI");
        r.settings.hdri = "hdri/golden_hour.hdr".to_string();
        r.settings.ssr = true;
        r.settings.raytrace = false;
        let (a, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        assert!(r.rt_cache.borrow().is_none(), "关光追应清空 BVH 缓存");
        assert!(r.pass_ms.get()[7] < 0.05, "关光追时段耗应为 0");
        r.settings.raytrace = true;
        r.settings.rt_strength = 0.85;
        let (b, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        assert!(r.rt_cache.borrow().is_some(), "开光追后 BVH 应入缓存");
        let rt_ms = r.pass_ms.get()[7];
        assert!(rt_ms > 0.0 && rt_ms < 5000.0, "光追阶段应有时耗（{rt_ms} ms）");
        assert!(r.pass_ms.get()[3] < 0.05, "光追开启时 SSR 被替代应为 0");
        let mut changed = 0usize;
        for (x, y) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
            let d = (x[0] as i32 - y[0] as i32).abs()
                + (x[1] as i32 - y[1] as i32).abs()
                + (x[2] as i32 - y[2] as i32).abs();
            if d > 8 {
                changed += 1;
            }
        }
        assert!(changed > 100, "光追反射应改写水晶区域像素（changed={changed}）");
        r.settings.raytrace = false;
        let (c, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        assert_eq!(a, c, "关掉光追应逐字节回到 SSR 画面");
        assert!(r.rt_cache.borrow().is_none(), "关掉后应清空 BVH 缓存");
    }

    #[test]
    fn s97_weather_presets_render_and_clear_is_bit_identical() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let cam = k.cam;
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        // 电影预设（暮色背景 + ACES + 曝光 1.12），关掉会干扰天气判定的大气雾 / 体积光 / 反射通道。
        r.settings = RenderSettings::preset(1);
        r.settings.shadows = true;
        r.settings.ssao = false;
        r.settings.ssr = false;
        r.settings.raytrace = false;
        r.settings.fog = false;
        r.settings.godrays = false;
        r.settings.probe = false;
        r.settings.weather_anim = false;
        r.settings.weather_time = 0.0;
        let _ = r.load_hdri("hdri/golden_hour.hdr").expect("加载示例 HDRI");
        r.settings.hdri = "hdri/golden_hour.hdr".to_string();

        let (clear_px, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        assert!(
            r.pass_ms.get()[8] < 0.05,
            "晴（天气通道关）天气段耗应为 0，实际 {}",
            r.pass_ms.get()[8]
        );

        // 暴风雪：画面必须大幅改写，天气段进入耗时，且同输入两次逐字节一致。
        crate::weather::apply_preset(&mut r.settings, 5);
        r.settings.weather_time = 0.0;
        let (blizz, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        let warm_ms = r.pass_ms.get()[8];
        assert!(warm_ms > 0.0 && warm_ms < 10_000.0, "天气段应有时耗（{warm_ms} ms）");
        let (blizz2, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        assert_eq!(blizz, blizz2, "暴风雪同设置 / 同时间相位必须逐字节一致");
        let mut changed = 0usize;
        let mut lum_clear = 0.0f64;
        let mut lum_blizz = 0.0f64;
        for (x, y) in clear_px.chunks_exact(4).zip(blizz.chunks_exact(4)) {
            lum_clear += (0.2126 * x[0] as f64 + 0.7152 * x[1] as f64 + 0.0722 * x[2] as f64) / 255.0;
            lum_blizz += (0.2126 * y[0] as f64 + 0.7152 * y[1] as f64 + 0.0722 * y[2] as f64) / 255.0;
            // 雪花清晰度低，按 RGB 曼哈顿差 > 12 计有效改动像素。
            let d = (x[0] as i32 - y[0] as i32).abs()
                + (x[1] as i32 - y[1] as i32).abs()
                + (x[2] as i32 - y[2] as i32).abs();
            if d > 12 {
                changed += 1;
            }
        }
        let n = (400 * 280) as f64;
        let mean_clear = lum_clear / n;
        let mean_blizz = lum_blizz / n;
        assert!(changed > 15_000, "暴风雪应大幅改写画面（changed={changed}）");
        assert!(
            mean_blizz > mean_clear + 0.06,
            "暴风雪白蒙应整体更亮（晴 {mean_clear:.3} → 暴风雪 {mean_blizz:.3}）"
        );

        // 时间相位变化：阵风 / 粒子位置变化 → 输出改变（动画帧）。
        r.settings.weather_time = 1.0;
        let (blizz_t1, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        assert_ne!(blizz, blizz_t1, "天气时间推进应改变粒子 / 阵风画面");
        let mut time_changed = 0usize;
        for (x, y) in blizz.chunks_exact(4).zip(blizz_t1.chunks_exact(4)) {
            if x[..3] != y[..3] {
                time_changed += 1;
            }
        }
        assert!(time_changed > 200, "时间推进应改动数百像素以上（实改 {time_changed}）");

        // 降雪 vs 暴风雪：能见度更低、雪更密 → 画面差异明显；纯雪预设也能出雪景。
        let mut snow = r.settings.clone();
        crate::weather::apply_preset(&mut snow, 4);
        snow.weather_time = 0.0;
        let mut r_snow = SceneRenderer::new(Some(&assets_dir()));
        r_snow.settings = snow.clone();
        let _ = r_snow.load_hdri("hdri/golden_hour.hdr").expect("加载示例 HDRI");
        r_snow.settings.hdri = "hdri/golden_hour.hdr".to_string();
        let (snow_px, _) = r_snow.render_pixels(k.doc.scene(), &cam, 400, 280);
        let mut snow_diff = 0usize;
        for (x, y) in snow_px.chunks_exact(4).zip(blizz.chunks_exact(4)) {
            let d = (x[0] as i32 - y[0] as i32).abs()
                + (x[1] as i32 - y[1] as i32).abs()
                + (x[2] as i32 - y[2] as i32).abs();
            if d > 10 {
                snow_diff += 1;
            }
        }
        assert!(snow_diff > 5_000, "雪与暴风雪应有明显差异（{snow_diff}）");

        // 地面积雪：同一雪景，积雪 0 → 1 应让下半屏（地面区域）更多像素变亮 / 改变。
        snow.weather_snow_cover = 0.0;
        r_snow.settings = snow.clone();
        let (snow_bare, _) = r_snow.render_pixels(k.doc.scene(), &cam, 400, 280);
        snow.weather_snow_cover = 1.0;
        r_snow.settings = snow;
        let (snow_cover_px, _) = r_snow.render_pixels(k.doc.scene(), &cam, 400, 280);
        let mut ground_changed = 0usize;
        let mut ground_lum_before = 0.0f64;
        let mut ground_lum_after = 0.0f64;
        for y in 0..280 {
            for x in 0..400 {
                let o = (y * 400 + x) * 4;
                let a = &snow_bare[o..o + 3];
                let b = &snow_cover_px[o..o + 3];
                let la = 0.2126 * a[0] as f64 + 0.7152 * a[1] as f64 + 0.0722 * a[2] as f64;
                let lb = 0.2126 * b[0] as f64 + 0.7152 * b[1] as f64 + 0.0722 * b[2] as f64;
                if y > 140 {
                    ground_lum_before += la;
                    ground_lum_after += lb;
                }
                let d = (a[0] as i32 - b[0] as i32).abs()
                    + (a[1] as i32 - b[1] as i32).abs()
                    + (a[2] as i32 - b[2] as i32).abs();
                if d > 8 {
                    ground_changed += 1;
                }
            }
        }
        assert!(
            ground_changed > 3_000,
            "积雪覆盖应改写大量地面像素（changed={ground_changed}）"
        );
        assert!(
            ground_lum_after > ground_lum_before + 400.0,
            "地面积雪应让下半屏变亮（{ground_lum_before:.0} → {ground_lum_after:.0}）"
        );

        // 恢复晴 + 清积雪：必须逐字节回到无天气画面，缓存键 / 阶段耗时同步归零。
        r.settings = RenderSettings::preset(1);
        r.settings.shadows = true;
        r.settings.ssao = false;
        r.settings.ssr = false;
        r.settings.raytrace = false;
        r.settings.fog = false;
        r.settings.godrays = false;
        r.settings.probe = false;
        r.settings.weather_anim = false;
        r.settings.weather_time = 0.0;
        r.settings.hdri = "hdri/golden_hour.hdr".to_string();
        let (back, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        assert_eq!(clear_px, back, "关天气后应逐字节回到无天气画面");
        assert!(r.pass_ms.get()[8] < 0.05, "关天气后天气段耗应为 0");
    }

    #[test]
    fn s98_rain_preset_is_dark_dense_and_animated() {
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let cam = k.cam;
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        r.settings = RenderSettings::preset(1);
        r.settings.shadows = true;
        r.settings.ssao = false;
        r.settings.ssr = false;
        r.settings.raytrace = false;
        r.settings.fog = false;
        r.settings.godrays = false;
        r.settings.probe = false;
        r.settings.weather_anim = false;
        r.settings.weather_time = 0.0;
        let _ = r.load_hdri("hdri/golden_hour.hdr").expect("加载示例 HDRI");
        r.settings.hdri = "hdri/golden_hour.hdr".to_string();
        let (clear_px, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);

        crate::weather::apply_preset(&mut r.settings, 3);
        r.settings.weather_time = 0.0;
        let (rain, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        assert!(r.pass_ms.get()[8] > 0.0 && r.pass_ms.get()[8] < 10_000.0);
        let (rain2, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        assert_eq!(rain, rain2, "雨天同设置 / 同时间必须逐字节一致（多线程分带不得引入竞态）");

        let mut changed = 0usize;
        let mut lum_clear = 0f64;
        let mut lum_rain = 0f64;
        let mut sky_clear = 0f64;
        let mut sky_rain = 0f64;
        let mut sky_n = 0f64;
        for y in 0..280usize {
            for x in 0..400usize {
                let o = (y * 400 + x) * 4;
                let a = &clear_px[o..o + 4];
                let b = &rain[o..o + 4];
                lum_clear += (0.2126 * a[0] as f64 + 0.7152 * a[1] as f64 + 0.0722 * a[2] as f64) / 255.0;
                lum_rain += (0.2126 * b[0] as f64 + 0.7152 * b[1] as f64 + 0.0722 * b[2] as f64) / 255.0;
                if y < 70 {
                    sky_clear += (0.2126 * a[0] as f64 + 0.7152 * a[1] as f64 + 0.0722 * a[2] as f64) / 255.0;
                    sky_rain += (0.2126 * b[0] as f64 + 0.7152 * b[1] as f64 + 0.0722 * b[2] as f64) / 255.0;
                    sky_n += 1.0;
                }
                let d = (a[0] as i32 - b[0] as i32).abs()
                    + (a[1] as i32 - b[1] as i32).abs()
                    + (a[2] as i32 - b[2] as i32).abs();
                if d > 10 {
                    changed += 1;
                }
            }
        }
        let n = (400 * 280) as f64;
        let mean_clear = lum_clear / n;
        let mean_rain = lum_rain / n;
        assert!(changed > 20_000, "雨天应大幅改写画面（changed={changed}）");
        let sky_clear_m = sky_clear / sky_n;
        let sky_rain_m = sky_rain / sky_n;
        assert!(
            sky_rain_m < sky_clear_m - 0.15,
            "暴雨天空应显著压暗（晴 {sky_clear_m:.3} → 雨 {sky_rain_m:.3}）"
        );
        assert!(
            mean_rain < mean_clear + 0.01,
            "暴雨整体不应比晴更亮（晴 {mean_clear:.3} → 雨 {mean_rain:.3}）"
        );

        // 雨丝 / 近景雨帘 / 地面涟漪 / 暴雨云都在动：时间推进 0.4 s 应改动大量像素。
        r.settings.weather_time = 0.4;
        let (rain_t, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        let mut time_changed = 0usize;
        for (a, b) in rain.chunks_exact(4).zip(rain_t.chunks_exact(4)) {
            if a[..3] != b[..3] {
                time_changed += 1;
            }
        }
        assert!(time_changed > 1_000, "雨动画应改动千像素以上（实改 {time_changed}）");
    }

    #[test]
    fn s98_rain_sky_replaces_procedural_bg_without_ibl() {
        // 用户真实配置：IBL 关（没有 HDRI 天空预填）+ bg = 1（暮色程序化背景）+ 雾 / 体积光 / 光追开。
        // 修复前后处理把天气写进 HDR 的天空又用暮色渐变盖掉，用户只看到紫粉色天空。
        let src = assets_dir().join("scenes/crystal_slice.scene");
        let k = crate::kernel_scene::open_for_test(&src).expect("打开真实场景");
        let cam = k.cam;
        let mut r = SceneRenderer::new(Some(&assets_dir()));
        r.settings = RenderSettings::preset(1);
        r.settings.ibl = false;
        r.settings.hdri.clear();
        r.settings.bg = 1;
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ssr = false;
        r.settings.raytrace = false;
        r.settings.fog = false;
        r.settings.godrays = false;
        r.settings.probe = false;
        r.settings.weather_anim = false;
        r.settings.weather_time = 0.0;
        let (clear, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);

        crate::weather::apply_preset(&mut r.settings, 3);
        let (rain, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        let mut clear_lum = 0.0f64;
        let mut rain_lum = 0.0f64;
        let mut rain_r = 0.0f64;
        let mut rain_g = 0.0f64;
        let mut rain_b = 0.0f64;
        let mut clear_r = 0.0f64;
        let mut clear_b = 0.0f64;
        let mut n = 0.0f64;
        for y in 0..70usize {
            for x in 0..400usize {
                let o = (y * 400 + x) * 4;
                let lc = (0.2126 * clear[o] as f64 + 0.7152 * clear[o + 1] as f64 + 0.0722 * clear[o + 2] as f64) / 255.0;
                let lr = (0.2126 * rain[o] as f64 + 0.7152 * rain[o + 1] as f64 + 0.0722 * rain[o + 2] as f64) / 255.0;
                clear_lum += lc;
                rain_lum += lr;
                rain_r += rain[o] as f64 / 255.0;
                rain_g += rain[o + 1] as f64 / 255.0;
                rain_b += rain[o + 2] as f64 / 255.0;
                clear_r += clear[o] as f64 / 255.0;
                clear_b += clear[o + 2] as f64 / 255.0;
                n += 1.0;
            }
        }
        clear_lum /= n;
        rain_lum /= n;
        rain_r /= n;
        rain_g /= n;
        rain_b /= n;
        clear_r /= n;
        clear_b /= n;
        // 旧 bug：雨天空被暮色渐变盖掉 → 与晴天几乎一模一样（紫粉，r 接近甚至高于 b）。修复后是冷调蓝灰。
        assert!(
            rain_r < rain_b * 0.92,
            "雨天空必须是冷调铅蓝灰而不是紫粉（雨 r={rain_r:.3} g={rain_g:.3} b={rain_b:.3}；晴 r={clear_r:.3} b={clear_b:.3}）"
        );
        assert!(
            rain_lum <= 0.45,
            "雨天空不能发白（lum={rain_lum:.3}）"
        );
        assert!(
            (rain_r - clear_r).abs() > 0.03 || (rain_b - clear_b).abs() > 0.03,
            "无 IBL 时雨天空必须替换暮色背景（晴 r={clear_r:.3} b={clear_b:.3} → 雨 r={rain_r:.3} b={rain_b:.3}，lum 晴 {clear_lum:.3} → 雨 {rain_lum:.3}）"
        );
        // 关回晴：无 IBL 时背景回到程序化暮色，逐字节还原。
        r.settings = RenderSettings::preset(1);
        r.settings.ibl = false;
        r.settings.hdri.clear();
        r.settings.bg = 1;
        r.settings.shadows = false;
        r.settings.ssao = false;
        r.settings.ssr = false;
        r.settings.raytrace = false;
        r.settings.fog = false;
        r.settings.godrays = false;
        r.settings.probe = false;
        r.settings.weather_anim = false;
        r.settings.weather_time = 0.0;
        let (back, _) = r.render_pixels(k.doc.scene(), &cam, 400, 280);
        assert_eq!(clear, back, "关天气后应逐字节回到暮色背景画面");
    }

    #[test]
    fn s98_weather_anim_scale_step_holds_30fps_budget() {
        // 超过 30 fps 预算（>37 ms）：收缩倍率；59 ms 时限幅 0.80 一档。
        let a = weather_anim_scale_step(1.0, 59.0);
        assert!((a - 0.80).abs() < 1e-4, "59 ms 应先缩到 0.80（got {a}）");
        // 同倍率继续按 sqrt(33/ms) 收敛。
        let b = weather_anim_scale_step(0.80, 45.0);
        assert!(b < 0.70 && b > 0.60, "45 ms 应缩到约 0.685（got {b}）");
        // 死区内不动：33 ms / 28 ms / 37 ms。
        assert_eq!(weather_anim_scale_step(0.73, 33.0), 0.73);
        assert_eq!(weather_anim_scale_step(0.73, 28.0), 0.73);
        assert_eq!(weather_anim_scale_step(0.73, 37.0), 0.73);
        // 富余（<28 ms）：回升，但单帧最多 ×1.05。
        let up = weather_anim_scale_step(0.50, 20.0);
        assert!((up - 0.525).abs() < 1e-4, "富余时应回升到 0.525（got {up}）");
        // 上下限：不低于 0.30、不高于 1.0；非法值回 1.0。
        assert_eq!(weather_anim_scale_step(0.30, 200.0), 0.30);
        assert_eq!(weather_anim_scale_step(1.0, 8.0), 1.0);
        assert_eq!(weather_anim_scale_step(1.0, 0.0), 1.0);
        assert_eq!(weather_anim_scale_step(f32::NAN, 40.0), 1.0);
        // 模拟收敛：帧耗时 = 54 ms × 倍率² + 5 ms（固定开销），最终应落进 33 ms 预算附近。
        let mut s = 1.0f32;
        for _ in 0..24 {
            let ms = 54.0 * s * s + 5.0;
            s = weather_anim_scale_step(s, ms);
        }
        let ms = 54.0 * s * s + 5.0;
        assert!(ms < 40.0, "收敛后帧耗时应 ≤ 40 ms（s={s:.3}, ms={ms:.1}）");
    }

}