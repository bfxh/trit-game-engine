//! 实体缩略图（场景树 / 检视器里的「实体照片」）。
//!
//! 每个实体的图标不是通用符号，而是用它在本场景里**真实的数据**、走视口同一套真渲染
//! （`crate::render3d::SceneRenderer`：真实贴图 + glb 网格 + 三光源 + 自发光 + z-buffer）
//! 现拍出来的一张 128×128 透明底照片：
//! - 几何 / 材质 / 灯光全部来自 `render3d`：`render.asset` → `assets.json` 材质与 `models/*.glb`
//!   网格，`render.half_mm` + `world_transform` 决定位置和大小；
//! - 镜头：对实体（整棵子树）的世界 AABB 求外接球，按垂直 fov 60° 自动框住，等距 3/4 视角；
//! - 子树摊得太开的空节点（`crystal-cluster` 的 8 颗水晶彼此离很远）只拍体积最大的那个子件，
//!   免得 128px 里每个子件只剩一两个像素；靠得近的组合（`rotated-sculpture` 的梁 + 柱）保留合体照；
//! - 没有任何可渲染几何的空实体走暖铜菱形兜底。
//!
//! 缩略图在第一次进场景工作区时生成一次，新建实体后自动补生成。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use eframe::egui;
use trit_scene::{ComponentValue, EntityId, Scene, Q30_ONE};

use crate::kernel_scene::OrbitCam;
use crate::render3d::SceneRenderer;

/// 缩略图分辨率：树里画成 24×24、悬停放大到 132×132，128 的源够清楚。
pub const THUMB_PX: u32 = 128;

/// 垂直半视场角的正弦（和 render3d 的透视相机一致：fov 60° → sin 30° = 0.5）。
const SIN_HALF_FOV: f32 = 0.5;

/// 资源面板用：`assets/textures/*.png` 的真实贴图缩略图。
pub struct AssetTex {
    pub name: String,
    pub w: u32,
    pub h: u32,
    pub handle: egui::TextureHandle,
}

pub struct ThumbCache {
    handles: HashMap<EntityId, egui::TextureHandle>,
    asset_textures: Vec<AssetTex>,
    assets_dir: Option<PathBuf>,
}

impl ThumbCache {
    pub fn new(scene_source: &Path) -> Self {
        let assets_dir = scene_source
            .parent()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf());
        Self {
            handles: HashMap::new(),
            asset_textures: Vec::new(),
            assets_dir,
        }
    }

    pub fn asset_textures(&self) -> &[AssetTex] {
        &self.asset_textures
    }

    pub fn assets_dir(&self) -> Option<&Path> {
        self.assets_dir.as_deref()
    }

    /// 读出 `assets/textures/*.png` 每一张真实贴图，上传成 egui 纹理（资源面板显示用）。
    fn ensure_asset_textures(&mut self, ctx: &egui::Context) {
        if !self.asset_textures.is_empty() {
            return;
        }
        let Some(dir) = self.assets_dir.as_ref().map(|d| d.join("textures")) else {
            return;
        };
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|x| x.eq_ignore_ascii_case("png")).unwrap_or(false))
            .collect();
        files.sort();
        for path in files {
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let Ok(img) = image::load_from_memory(&bytes) else { continue };
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let handle = ctx.load_texture(
                format!("asset-texture-{}", name),
                ci,
                egui::TextureOptions::LINEAR,
            );
            self.asset_textures.push(AssetTex { name, w, h, handle });
        }
    }

    pub fn get(&self, id: EntityId) -> Option<&egui::TextureHandle> {
        self.handles.get(&id)
    }

    /// 丢弃所有实体缩略图（组件 / 变换 / 场景改了之后调用；下一次 `ensure` 按新场景重拍）。
    pub fn invalidate_all(&mut self) {
        self.handles.clear();
    }

    /// 给场景里还没有缩略图的实体补生成（首次调用时全量生成）：
    /// 走 `renderer` 真渲染（和视口同一套材质 / 网格 / 光照），只渲染该实体的子树。
    pub fn ensure(&mut self, ctx: &egui::Context, scene: &Scene, renderer: &SceneRenderer) {
        self.ensure_asset_textures(ctx);
        for id in scene.entities() {
            if self.handles.contains_key(&id) {
                continue;
            }
            let (rgba, px) = render_entity_thumb(scene, id, renderer);
            let img = egui::ColorImage::from_rgba_unmultiplied(
                [px as usize, px as usize],
                &rgba,
            );
            let handle = ctx.load_texture(
                format!("entity-thumb-{}", id),
                img,
                egui::TextureOptions::LINEAR,
            );
            self.handles.insert(id, handle);
        }
    }
}

// ───────────────────────────── 真渲染拍实体照片 ─────────────────────────────

fn subtree_ids(scene: &Scene, root: EntityId) -> Vec<EntityId> {
    fn walk(scene: &Scene, id: EntityId, out: &mut Vec<EntityId>, depth: usize) {
        if depth > 32 || out.contains(&id) {
            return;
        }
        out.push(id);
        for &c in scene.children(id) {
            walk(scene, c, out, depth + 1);
        }
    }
    let mut out = Vec::new();
    walk(scene, root, &mut out, 0);
    out
}

fn half_of(ent: &trit_scene::Entity) -> [f32; 3] {
    match ent.component("render.half_mm") {
        Some(ComponentValue::Vec3i(v)) if v.iter().all(|a| *a > 0) => {
            [v[0] as f32, v[1] as f32, v[2] as f32]
        }
        _ => [500.0, 500.0, 500.0],
    }
}

/// 有可渲染几何（`render.asset` > 0）且可见的实体才会出现在照片里。
fn is_geo(scene: &Scene, id: EntityId) -> bool {
    match scene.entity(id) {
        Some(e) => {
            e.visible().unwrap_or(true)
                && matches!(e.component("render.asset"), Some(ComponentValue::Int(v)) if *v > 0)
        }
        None => false,
    }
}

/// 实体盒体在世界空间的 AABB：`(min, max)`。
fn geo_aabb(scene: &Scene, id: EntityId) -> Option<([f32; 3], [f32; 3])> {
    let ent = scene.entity(id)?;
    let aff = scene.world_transform(id).ok()?;
    let half = half_of(ent);
    // 世界基向量列（mm）：和 render3d 同一套 world = t + Σ B[axis]·local[axis]。
    let mut b = [[0.0f32; 3]; 3];
    for axis in 0..3 {
        for row in 0..3 {
            b[axis][row] = aff.linear[row][axis] as f32 / Q30_ONE as f32;
        }
    }
    let t = [
        aff.translation[0] as f32,
        aff.translation[1] as f32,
        aff.translation[2] as f32,
    ];
    let mut mn = [f32::INFINITY; 3];
    let mut mx = [f32::NEG_INFINITY; 3];
    for &sx in &[-1.0f32, 1.0] {
        for &sy in &[-1.0f32, 1.0] {
            for &sz in &[-1.0f32, 1.0] {
                let l = [sx * half[0], sy * half[1], sz * half[2]];
                for row in 0..3 {
                    let v = t[row] + b[0][row] * l[0] + b[1][row] * l[1] + b[2][row] * l[2];
                    mn[row] = mn[row].min(v);
                    mx[row] = mx[row].max(v);
                }
            }
        }
    }
    Some((mn, mx))
}

/// 子树摊得太开的空节点（`crystal-cluster` 的 8 颗水晶）：子件中心跨度 > 6×最大半尺寸时，
/// 只拍体积最大的那个子件当「主镜头」；靠得近的组合返回 `None`（保留合体照）。
fn pick_hero(scene: &Scene, geo: &[EntityId]) -> Option<EntityId> {
    if geo.len() <= 1 {
        return geo.first().copied();
    }
    let mut mn = [f32::INFINITY; 3];
    let mut mx = [f32::NEG_INFINITY; 3];
    let mut max_half = 0.0f32;
    let mut best = (0.0f64, geo[0]);
    for &id in geo {
        let Some(ent) = scene.entity(id) else { continue };
        let Ok(aff) = scene.world_transform(id) else { continue };
        for a in 0..3 {
            let c = aff.translation[a] as f32;
            mn[a] = mn[a].min(c);
            mx[a] = mx[a].max(c);
        }
        let h = half_of(ent);
        max_half = max_half.max(h[0].max(h[1]).max(h[2]));
        let vol = h[0] as f64 * h[1] as f64 * h[2] as f64;
        if vol > best.0 {
            best = (vol, id);
        }
    }
    let spread = (0..3).map(|a| mx[a] - mn[a]).fold(0.0f32, f32::max);
    if spread > 6.0 * max_half.max(1.0) {
        Some(best.1)
    } else {
        None
    }
}

/// 真渲染拍一张实体照片：返回 `(RGBA8 直通 alpha, 边长 px)`。
/// 相机由子树的世界 AABB 自动框：外接球装进垂直 fov 60° 的视锥，再留 8% 边距。
pub fn render_entity_thumb(scene: &Scene, root: EntityId, renderer: &SceneRenderer) -> (Vec<u8>, u32) {
    let sub = subtree_ids(scene, root);
    let mut geo: Vec<EntityId> = sub.iter().copied().filter(|id| is_geo(scene, *id)).collect();
    if geo.is_empty() {
        return (fallback_diamond(THUMB_PX as usize), THUMB_PX);
    }
    if let Some(hero) = pick_hero(scene, &geo) {
        geo = subtree_ids(scene, hero)
            .into_iter()
            .filter(|id| is_geo(scene, *id))
            .collect();
        if geo.is_empty() {
            return (fallback_diamond(THUMB_PX as usize), THUMB_PX);
        }
    }
    let mut mn = [f32::INFINITY; 3];
    let mut mx = [f32::NEG_INFINITY; 3];
    for &id in &geo {
        if let Some((a, b)) = geo_aabb(scene, id) {
            for k in 0..3 {
                mn[k] = mn[k].min(a[k]);
                mx[k] = mx[k].max(b[k]);
            }
        }
    }
    if !mn[0].is_finite() {
        return (fallback_diamond(THUMB_PX as usize), THUMB_PX);
    }
    let center = [
        (mn[0] + mx[0]) * 0.5,
        (mn[1] + mx[1]) * 0.5,
        (mn[2] + mx[2]) * 0.5,
    ];
    let half_diag = 0.5 * (mx[0] - mn[0]).hypot(mx[1] - mn[1]).hypot(mx[2] - mn[2]);
    let radius = half_diag.max(1.0);
    // 外接球刚好装进垂直 fov 60° 的视锥：dist = R / sin(fov/2) = 2R，再留 8% 边距。
    let dist = (radius / SIN_HALF_FOV * 1.08).max(600.0);
    let cam = OrbitCam {
        target: center,
        yaw: 35.0,
        pitch: -28.0,
        dist,
    };
    let set: BTreeSet<EntityId> = geo.iter().copied().collect();
    let (rgba, _tris) = renderer.render_pixels_subset(scene, Some(&set), &cam, THUMB_PX, THUMB_PX);
    if !rgba.chunks_exact(4).any(|p| p[3] > 0) {
        // 极端情况（例如实体被隐藏 / 视锥没套住）：退回菱形，别给空图。
        return (fallback_diamond(THUMB_PX as usize), THUMB_PX);
    }
    (rgba, THUMB_PX)
}

/// 没有任何可渲染几何的空实体 / 空节点：一个暖铜菱形标记。
fn fallback_diamond(px: usize) -> Vec<u8> {
    let mut rgba = vec![0u8; px * px * 4];
    let c = px as f32 * 0.5;
    let r = px as f32 * 0.36;
    for y in 0..px {
        for x in 0..px {
            let d = (x as f32 + 0.5 - c).abs() / r * 0.72 + (y as f32 + 0.5 - c).abs() / r;
            let o = (y * px + x) * 4;
            if d <= 1.0 {
                let t = (d as f32).clamp(0.0, 1.0);
                rgba[o] = (242.0 - 30.0 * t) as u8;
                rgba[o + 1] = (194.0 - 60.0 * t) as u8;
                rgba[o + 2] = (107.0 - 40.0 * t) as u8;
                rgba[o + 3] = 255;
            } else if d <= 1.14 {
                rgba[o] = 240;
                rgba[o + 1] = 216;
                rgba[o + 2] = 180;
                rgba[o + 3] = 140;
            }
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 人工看效果用：`THUMB_DUMP=目录 cargo test -p editor-app dump_entity_thumbs -- --ignored --nocapture`
    /// 把真实 crystal_slice.scene 每个实体的真渲染缩略图写成 PNG（透明底铺深灰方便看）。
    #[test]
    #[ignore]
    fn dump_entity_thumbs() {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scenes/crystal_slice.scene");
        let work = std::env::temp_dir().join(format!("trit-thumb-dump-{}", std::process::id()));
        std::fs::create_dir_all(&work).unwrap();
        let dst = work.join("crystal_slice.scene");
        std::fs::copy(&src, &dst).unwrap();
        let doc = trit_editor::SceneDocument::open(&dst).unwrap();
        let scene = doc.scene();
        let assets = src.parent().unwrap().parent().unwrap();
        let renderer = SceneRenderer::new(Some(assets));
        let out_dir = std::env::var("THUMB_DUMP")
            .map(PathBuf::from)
            .unwrap_or_else(|_| work.join("out"));
        let _ = std::fs::create_dir_all(&out_dir);
        for id in scene.entities() {
            let (rgba, px) = render_entity_thumb(scene, id, &renderer);
            let mut img = image::RgbaImage::new(px, px);
            for (i, p) in rgba.chunks_exact(4).enumerate() {
                let (x, y) = ((i as u32) % px, (i as u32) / px);
                let a = p[3] as u32;
                // 叠到 #2a2118 深底上，方便肉眼看
                let bg = [0x2au32, 0x21, 0x18];
                let mix = |c: u8, b: u32| ((c as u32 * a + b * (255 - a)) / 255) as u8;
                img.put_pixel(x, y, image::Rgba([mix(p[0], bg[0]), mix(p[1], bg[1]), mix(p[2], bg[2]), 255]));
            }
            let name = scene.name(id).unwrap_or("unnamed").replace(['/', '\\', ' '], "_");
            img.save(out_dir.join(format!("{:02}_{}.png", id.to_string().replace('#', ""), name)))
                .unwrap();
        }
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn real_scene_entities_get_real_rendered_thumbs() {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scenes/crystal_slice.scene");
        let work = std::env::temp_dir().join(format!("trit-thumb-test-{}", std::process::id()));
        std::fs::create_dir_all(&work).unwrap();
        let dst = work.join("crystal_slice.scene");
        std::fs::copy(&src, &dst).unwrap();
        let doc = trit_editor::SceneDocument::open(&dst).unwrap();
        let scene = doc.scene();
        let assets = src.parent().unwrap().parent().unwrap();
        let renderer = SceneRenderer::new(Some(assets));
        assert!(
            renderer.mesh_count() > 0 && renderer.texture_count() > 0,
            "缩略图必须用真实资产渲染器（glb 网格 + 贴图）"
        );

        let mut cluster = None;
        let mut tower = None;
        let mut sculp = None;
        for id in scene.entities() {
            match scene.name(id) {
                Some("crystal-cluster") => cluster = Some(id),
                Some("tower-1") => tower = Some(id),
                Some("rotated-sculpture") => sculp = Some(id),
                _ => {}
            }
        }
        let (cluster, tower, sculp) = (cluster.unwrap(), tower.unwrap(), sculp.unwrap());
        let opaque = |buf: &[u8]| buf.chunks_exact(4).filter(|p| p[3] == 255).count();

        // crystal-cluster：子树有 8 个真实水晶子件，摊得太开 → 主镜头只拍一颗水晶
        let geo: Vec<EntityId> = subtree_ids(scene, cluster)
            .into_iter()
            .filter(|id| is_geo(scene, *id))
            .collect();
        assert_eq!(geo.len(), 8, "crystal-cluster 子树确实有 8 个真实水晶子件");
        let hero = pick_hero(scene, &geo).expect("摊得太开的空节点应选主镜头子件");
        assert!(geo.contains(&hero));

        let (a, pa) = render_entity_thumb(scene, cluster, &renderer);
        let (b, pb) = render_entity_thumb(scene, tower, &renderer);
        assert_eq!((pa, pb), (THUMB_PX, THUMB_PX));
        assert_eq!(a.len(), (THUMB_PX * THUMB_PX * 4) as usize);
        assert_ne!(a, b, "不同实体必须拍出不同的真渲染照片");
        assert!(opaque(&a) > 300, "水晶缩略图应画满一定像素，实际 {}", opaque(&a));
        assert!(opaque(&b) > 180, "塔缩略图应画满一定像素，实际 {}", opaque(&b));
        // 真渲染才有的细节：照片里不止一种颜色（贴图 + 光照 + 自发光），不是平涂色块
        let distinct = |buf: &[u8]| -> usize {
            let mut s = BTreeSet::new();
            for p in buf.chunks_exact(4) {
                if p[3] == 255 {
                    s.insert((p[0] / 8, p[1] / 8, p[2] / 8));
                }
            }
            s.len()
        };
        assert!(distinct(&a) >= 6, "水晶真渲染照片应有光照/贴图层次，实际色阶 {}", distinct(&a));
        assert!(distinct(&b) >= 4, "塔真渲染照片应有层次，实际色阶 {}", distinct(&b));

        // 靠得近的组合（rotated-sculpture：横梁 + 立柱）保留合体照（不选主镜头）
        let sculp_geo: Vec<EntityId> = subtree_ids(scene, sculp)
            .into_iter()
            .filter(|id| is_geo(scene, *id))
            .collect();
        assert_eq!(sculp_geo.len(), 2, "rotated-sculpture 应有两个可渲染子件");
        assert!(pick_hero(scene, &sculp_geo).is_none());
        let (c, _) = render_entity_thumb(scene, sculp, &renderer);
        assert!(opaque(&c) > 250, "合体照应画满一定像素，实际 {}", opaque(&c));

        // 全空实体走菱形兜底
        let d = fallback_diamond(THUMB_PX as usize);
        assert!(opaque(&d) > 2000);
        let _ = std::fs::remove_dir_all(&work);
    }
}