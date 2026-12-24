//! 第 51 轮：特效预览舞台的 3D 人物网格（方块头）。
//!
//! 人物模型：Quaternius《Ultimate Modular Men Pack》中的 Casual Character，
//! 许可：CC0 1.0 Universal（公有领域贡献，可商用、可修改、无需署名）。
//! 模型页：https://poly.pizza/m/kZ3DmIoGip ；作者：https://poly.pizza/u/Quaternius
//! 原始 GLB 与许可说明留档在 `editor-app/assets/models/`。
//!
//! 改动：原头部网格整体去掉，换成按原头部包围盒定位的方块头；身体按静止站姿烘焙、
//! 归一化到 1.85 m 并面向 -Z（对准舞台相机），3 cm 顶点聚类简化到约 2000 个三角形。
//! 数据由 `scripts/vfx-build/gen_stage_actor.py` 生成到 `editor-app/assets/stage_actor.bin`，
//! 这里在首次使用时解析并缓存；每个三角形的法线在加载时算好，绘制时只做投影与明暗。

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

const DATA: &[u8] = include_bytes!("../assets/stage_actor.bin");
const MAGIC: &[u8; 4] = b"STA1";
const HEADER_BYTES: usize = 4 + 4 + 4 + 16;
/// 方块头的基色（暖灰石头色，受光后与衣服区分开）。
pub const CUBE_RGB: [u8; 3] = [150, 140, 126];

#[derive(Clone, Copy, Debug)]
pub struct ActorTri {
    /// 三个顶点在 `verts` 里的下标
    pub i: [u16; 3],
    /// 材质基色（sRGB）
    pub rgb: [u8; 3],
    /// 世界空间面法线（朝外，按三角形绕向算好）
    pub n: [f32; 3],
}

#[derive(Clone, Debug)]
pub struct ActorMesh {
    pub verts: Vec<[f32; 3]>,
    pub tris: Vec<ActorTri>,
    /// 方块头中心（米，世界坐标）；自定义模型没有方块头（cube_size = 0）。
    pub cube_center: [f32; 3],
    /// 方块头边长（米）
    pub cube_size: f32,
}

static MESH: OnceLock<ActorMesh> = OnceLock::new();

/// 全局只解析一次的人物网格。
pub fn mesh() -> &'static ActorMesh {
    MESH.get_or_init(|| parse(DATA).expect("舞台人物网格数据损坏"))
}

/// 解析 `stage_actor.bin` 并预算每个三角形的法线；数据不合法返回 `None`。
pub fn parse(data: &[u8]) -> Option<ActorMesh> {
    if data.len() < HEADER_BYTES || &data[0..4] != MAGIC {
        return None;
    }
    let nv = u32::from_le_bytes(data[4..8].try_into().ok()?) as usize;
    let nt = u32::from_le_bytes(data[8..12].try_into().ok()?) as usize;
    if nv == 0 || nt == 0 || nv > 0xFFFF {
        return None;
    }
    let read_f32 = |off: usize| f32::from_le_bytes(data[off..off + 4].try_into().unwrap());
    let cube_center = [read_f32(12), read_f32(16), read_f32(20)];
    let cube_size = read_f32(24);
    if !cube_center.iter().all(|v| v.is_finite()) || !cube_size.is_finite() || cube_size <= 0.05 {
        return None;
    }
    let v_off = HEADER_BYTES;
    let i_off = v_off.checked_add(nv.checked_mul(12)?)?;
    let c_off = i_off.checked_add(nt.checked_mul(6)?)?;
    let end = c_off.checked_add(nt.checked_mul(3)?)?;
    if data.len() < end {
        return None;
    }
    let mut verts = Vec::with_capacity(nv);
    for k in 0..nv {
        let o = v_off + k * 12;
        let v = [
            f32::from_le_bytes(data[o..o + 4].try_into().unwrap()),
            f32::from_le_bytes(data[o + 4..o + 8].try_into().unwrap()),
            f32::from_le_bytes(data[o + 8..o + 12].try_into().unwrap()),
        ];
        if !v.iter().all(|x| x.is_finite()) {
            return None;
        }
        verts.push(v);
    }
    let mut tris = Vec::with_capacity(nt);
    for k in 0..nt {
        let io = i_off + k * 6;
        let i = [
            u16::from_le_bytes(data[io..io + 2].try_into().unwrap()) as usize,
            u16::from_le_bytes(data[io + 2..io + 4].try_into().unwrap()) as usize,
            u16::from_le_bytes(data[io + 4..io + 6].try_into().unwrap()) as usize,
        ];
        if i.iter().any(|&x| x >= nv) {
            return None;
        }
        let co = c_off + k * 3;
        let rgb = [data[co], data[co + 1], data[co + 2]];
        let a = verts[i[0]];
        let b = verts[i[1]];
        let c = verts[i[2]];
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        let n = if len > 1e-8 {
            [n[0] / len, n[1] / len, n[2] / len]
        } else {
            [0.0, 1.0, 0.0]
        };
        tris.push(ActorTri {
            i: [i[0] as u16, i[1] as u16, i[2] as u16],
            rgb,
            n,
        });
    }
    Some(ActorMesh {
        verts,
        tris,
        cube_center,
        cube_size,
    })
}

/// 方块头的 6 个外表面：每个面 4 个角点（逆时针朝外）+ 朝外的面法线。
/// 面顺序：前(-Z)、后(+Z)、左(-X)、右(+X)、上(+Y)、下(-Y)。
pub fn cube_faces(m: &ActorMesh) -> [([[f32; 3]; 4], [f32; 3]); 6] {
    let c = m.cube_center;
    let h = m.cube_size * 0.5;
    let p = |x: f32, y: f32, z: f32| [c[0] + x * h, c[1] + y * h, c[2] + z * h];
    [
        ([p(-1.0, -1.0, -1.0), p(1.0, -1.0, -1.0), p(1.0, 1.0, -1.0), p(-1.0, 1.0, -1.0)], [0.0, 0.0, -1.0]),
        ([p(1.0, -1.0, 1.0), p(-1.0, -1.0, 1.0), p(-1.0, 1.0, 1.0), p(1.0, 1.0, 1.0)], [0.0, 0.0, 1.0]),
        ([p(-1.0, -1.0, 1.0), p(-1.0, -1.0, -1.0), p(-1.0, 1.0, -1.0), p(-1.0, 1.0, 1.0)], [-1.0, 0.0, 0.0]),
        ([p(1.0, -1.0, -1.0), p(1.0, -1.0, 1.0), p(1.0, 1.0, 1.0), p(1.0, 1.0, -1.0)], [1.0, 0.0, 0.0]),
        ([p(-1.0, 1.0, -1.0), p(1.0, 1.0, -1.0), p(1.0, 1.0, 1.0), p(-1.0, 1.0, 1.0)], [0.0, 1.0, 0.0]),
        ([p(-1.0, -1.0, 1.0), p(1.0, -1.0, 1.0), p(1.0, -1.0, -1.0), p(-1.0, -1.0, -1.0)], [0.0, -1.0, 0.0]),
    ]
}

// ─────────────────────────── 第 68 轮：自定义舞台模型 ───────────────────────────

/// 当前自定义舞台模型（全局一份，界面导入后立刻替换「自定义」舞台）。
#[derive(Clone)]
pub struct CustomModel {
    pub name: String,
    pub path: String,
    pub mesh: Arc<ActorMesh>,
}

static CUSTOM: OnceLock<Mutex<Option<CustomModel>>> = OnceLock::new();

fn custom_cell() -> &'static Mutex<Option<CustomModel>> {
    CUSTOM.get_or_init(|| Mutex::new(None))
}

/// 当前已加载的自定义舞台模型网格；未导入时为 `None`。
pub fn custom_model() -> Option<Arc<ActorMesh>> {
    custom_cell().lock().ok().and_then(|g| g.as_ref().map(|c| c.mesh.clone()))
}

/// (显示名, 路径)
pub fn custom_model_info() -> Option<(String, String)> {
    custom_cell()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|c| (c.name.clone(), c.path.clone())))
}

pub fn clear_custom_model() {
    if let Ok(mut g) = custom_cell().lock() {
        *g = None;
    }
}

/// 把读取到的原始顶点 / 三角形烘焙成舞台用的 1.85 m 模型：脚底贴地、水平居中、按高度等比缩放。
/// `tris` 里是 (三个顶点下标, sRGB 基色)。
pub fn bake_mesh(verts: Vec<[f32; 3]>, tris: Vec<([usize; 3], [u8; 3])>) -> Result<ActorMesh, String> {
    if verts.is_empty() || tris.is_empty() {
        return Err("模型里没有可用的三角形".into());
    }
    if verts.iter().any(|v| !v.iter().all(|x| x.is_finite())) {
        return Err("模型顶点含非法数值（NaN / Inf）".into());
    }
    if verts.len() > 0xFFFF {
        return Err(format!("顶点太多（{} 个，上限 65535）；请先减面再导入", verts.len()));
    }
    if tris.len() > 30_000 {
        return Err(format!("三角形太多（{} 个，上限 30000）；请先减面再导入", tris.len()));
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in &verts {
        for a in 0..3 {
            min[a] = min[a].min(v[a]);
            max[a] = max[a].max(v[a]);
        }
    }
    let mut height = max[1] - min[1];
    if height < 1e-3 {
        height = (max[0] - min[0]).max(max[2] - min[2]);
    }
    if height < 1e-5 {
        return Err("模型尺寸为 0".into());
    }
    // 目标高度 1.85 m（跟内置人物同高），脚底 y=0，水平中心在原点
    let scale = 1.85 / height;
    let cx = (min[0] + max[0]) * 0.5;
    let cz = (min[2] + max[2]) * 0.5;
    let verts: Vec<[f32; 3]> = verts
        .into_iter()
        .map(|v| [(v[0] - cx) * scale, (v[1] - min[1]) * scale, (v[2] - cz) * scale])
        .collect();
    let mut out_tris = Vec::with_capacity(tris.len());
    for (i, rgb) in tris {
        if i.iter().any(|&x| x >= verts.len()) {
            return Err("模型面引用了不存在的顶点".into());
        }
        if i[0] == i[1] || i[1] == i[2] || i[0] == i[2] {
            continue;
        }
        let a = verts[i[0]];
        let b = verts[i[1]];
        let c = verts[i[2]];
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len < 1e-10 {
            continue;
        }
        out_tris.push(ActorTri {
            i: [i[0] as u16, i[1] as u16, i[2] as u16],
            rgb,
            n: [n[0] / len, n[1] / len, n[2] / len],
        });
    }
    if out_tris.is_empty() {
        return Err("模型三角形全部退化".into());
    }
    Ok(ActorMesh {
        verts,
        tris: out_tris,
        cube_center: [0.0, 0.0, 0.0],
        cube_size: 0.0,
    })
}

/// 解析 Wavefront `.obj` 文本（支持 v / f，面支持 v、v/vt、v/vt/vn、负下标，自动扇形三角化）。
/// 所有面使用同一套暖灰基色（明暗由舞台灯光实时计算）。
pub fn parse_obj(text: &str) -> Result<ActorMesh, String> {
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<([usize; 3], [u8; 3])> = Vec::new();
    let base_rgb = [182u8, 170, 154];
    for (ln, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let c: Vec<f32> = it.take(3).filter_map(|t| t.parse().ok()).collect();
                if c.len() != 3 {
                    return Err(format!("OBJ 第 {} 行顶点格式不对", ln + 1));
                }
                verts.push([c[0], c[1], c[2]]);
            }
            Some("f") => {
                let mut idx: Vec<usize> = Vec::new();
                for tok in it {
                    let first = tok.split('/').next().unwrap_or("");
                    let raw: i32 = first
                        .parse()
                        .map_err(|_| format!("OBJ 第 {} 行面下标无法解析：{tok}", ln + 1))?;
                    let i = if raw < 0 {
                        (verts.len() as i32 + raw) as usize
                    } else if raw > 0 {
                        (raw - 1) as usize
                    } else {
                        return Err(format!("OBJ 第 {} 行面下标不能为 0", ln + 1));
                    };
                    if i >= verts.len() {
                        return Err(format!("OBJ 第 {} 行面引用了不存在的顶点", ln + 1));
                    }
                    idx.push(i);
                }
                if idx.len() < 3 {
                    continue;
                }
                for k in 1..idx.len() - 1 {
                    tris.push(([idx[0], idx[k], idx[k + 1]], base_rgb));
                }
            }
            _ => {}
        }
    }
    bake_mesh(verts, tris)
}

/// 读 `.glb`（第一个网格的 POSITION / indices，静止姿势）并烘焙成舞台模型。
pub fn load_glb_model(path: &Path) -> Result<ActorMesh, String> {
    let (pos, idx) = crate::render3d::load_glb_world_mesh(path).ok_or_else(|| {
        "读不出 .glb 网格（需为含 POSITION 与 indices 的单文件 .glb）".to_string()
    })?;
    let base_rgb = [182u8, 170, 154];
    let mut tris = Vec::with_capacity(idx.len());
    for t in idx {
        tris.push(([t[0] as usize, t[1] as usize, t[2] as usize], base_rgb));
    }
    bake_mesh(pos, tris)
}

/// 从磁盘导入自定义舞台模型：按扩展名分派 `.glb` / `.obj`。成功后替换全局自定义模型。
pub fn load_custom_model(path: &Path) -> Result<(String, usize, usize), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let mesh = match ext.as_str() {
        "glb" => load_glb_model(path)?,
        "obj" => {
            let text = std::fs::read_to_string(path).map_err(|e| format!("读不了模型文件：{e}"))?;
            parse_obj(&text)?
        }
        _ => return Err("只支持 .glb 或 .obj 模型文件".into()),
    };
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("自定义模型")
        .to_string();
    let nv = mesh.verts.len();
    let nt = mesh.tris.len();
    if let Ok(mut g) = custom_cell().lock() {
        *g = Some(CustomModel {
            name: name.clone(),
            path: path.display().to_string(),
            mesh: Arc::new(mesh),
        });
    }
    Ok((name, nv, nt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_actor_mesh_loads_and_is_low_poly() {
        let m = mesh();
        assert_eq!(m.verts.len(), 1065);
        assert_eq!(m.tris.len(), 2198);
        assert!(m.tris.len() <= 2600, "人物网格要控制在低模预算内（每帧实时投影绘制）");
        let min_y = m.verts.iter().map(|v| v[1]).fold(f32::INFINITY, f32::min);
        let max_y = m.verts.iter().map(|v| v[1]).fold(f32::NEG_INFINITY, f32::max);
        assert!(min_y.abs() < 0.02, "脚底应贴地：{min_y}");
        assert!((1.45..1.65).contains(&max_y), "身体顶部应停在脖子附近：{max_y}");
        for t in &m.tris {
            let len = (t.n[0] * t.n[0] + t.n[1] * t.n[1] + t.n[2] * t.n[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-3, "法线应为单位向量：{len}");
            assert!(t.i.iter().all(|&i| (i as usize) < m.verts.len()));
        }
    }

    #[test]
    fn cube_head_sits_on_neck_and_reaches_actor_height() {
        let m = mesh();
        let c = m.cube_center;
        let s = m.cube_size;
        assert!((0.30..0.42).contains(&s), "方块头边长应在 0.30–0.42 m 之间：{s}");
        assert!(((c[1] + s * 0.5) - 1.85).abs() < 0.01, "方块头顶面应与 1.85 m 齐平");
        let bottom = c[1] - s * 0.5;
        assert!((1.40..1.60).contains(&bottom), "方块头底部应压住脖子：{bottom}");
        let faces = cube_faces(m);
        let mut normals: Vec<[i32; 3]> = faces
            .iter()
            .map(|(_, n)| [n[0].round() as i32, n[1].round() as i32, n[2].round() as i32])
            .collect();
        normals.sort();
        normals.dedup();
        assert_eq!(normals.len(), 6, "方块头应有 6 个不同朝向的面");
    }

    #[test]
    fn parse_rejects_bad_or_truncated_data() {
        assert!(parse(b"").is_none());
        assert!(parse(b"BAD!0000000000000000000000000000").is_none());
        assert!(parse(&DATA[..HEADER_BYTES + 5]).is_none());
    }

    #[test]
    fn s68_obj_parses_bakes_to_stage_height_and_rejects_bad() {
        // 一个 4m 高、偏在一边的四面体：应缩到 1.85m、脚底 y=0、水平居中
        let obj = "v 10 5 0\nv 11 5 0\nv 10 5 1\nv 10 9 0\nf 1 2 3\nf 1 4 2\nf 2 4 3\nf 3 4 1\n";
        let m = parse_obj(obj).unwrap();
        assert_eq!(m.verts.len(), 4);
        assert_eq!(m.tris.len(), 4);
        let min_y = m.verts.iter().map(|v| v[1]).fold(f32::INFINITY, f32::min);
        let max_y = m.verts.iter().map(|v| v[1]).fold(f32::NEG_INFINITY, f32::max);
        assert!(min_y.abs() < 1e-4, "脚底贴地：{min_y}");
        assert!((max_y - 1.85).abs() < 1e-3, "缩放后总高 1.85：{max_y}");
        let cx = m.verts.iter().map(|v| v[0]).sum::<f32>() / 4.0;
        assert!(cx.abs() < 0.2, "略有偏移但不应还停在 x=10 附近");
        assert_eq!(m.cube_size, 0.0, "自定义模型不加方块头");
        for t in &m.tris {
            let len = (t.n[0] * t.n[0] + t.n[1] * t.n[1] + t.n[2] * t.n[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-3);
        }
        // 负下标（从末尾数）也支持
        let quad = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf -4 -3 -2 -1\n";
        let q = parse_obj(quad).unwrap();
        assert_eq!(q.tris.len(), 2);
        assert!(parse_obj("v 0 0 0\nf 1 2 3\n").is_err(), "面引用越界应报错");
        assert!(parse_obj("f 1 2 3\n").is_err());
        assert!(parse_obj("").is_err());
    }
    #[test]
    fn s68_glb_world_import_merges_all_meshes_with_node_transforms() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/models/actor_casual_cc0.glb");
        let m = load_glb_model(&p).expect("bundled GLB should import");
        assert!(m.cube_size <= 0.05, "custom model has no cube head");
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for v in &m.verts {
            for a in 0..3 {
                min[a] = min[a].min(v[a]);
                max[a] = max[a].max(v[a]);
            }
        }
        let h = max[1] - min[1];
        let w = max[0] - min[0];
        let d = max[2] - min[2];
        let mut max_edge = 0.0f32;
        for t in &m.tris {
            for (a, b) in [(t.i[0], t.i[1]), (t.i[1], t.i[2]), (t.i[2], t.i[0])] {
                let pa = m.verts[a as usize];
                let pb = m.verts[b as usize];
                let e = ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2)).sqrt();
                if e > max_edge {
                    max_edge = e;
                }
            }
        }
        assert!(max_edge < 0.8, "mesh triangulation has a huge edge {max_edge}");
        assert!((h - 1.85).abs() < 0.02, "normalized height {h}");
        assert!(w > 1.0 && w < 2.2, "full character width {w}, not a single shoe/strand");
        assert!(d < 1.0, "depth {d} should stay near a human body");
        assert!(m.verts.len() > 4000, "all primitives merged, got {}", m.verts.len());
        assert!(m.tris.len() > 2000, "all primitives merged, got {}", m.tris.len());
        assert!(min[1].abs() < 0.001, "soles on ground");
    }

}
